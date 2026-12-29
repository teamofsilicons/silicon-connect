//! Silicon Accounts: access-token verification, the cached account rows Silicon Connect
//! keeps (kind, current id, custodian, revocation), and the custodian circle.
//!
//! The account `uuid` (JWT `sub`) is permanent and is what every record stores.
//! The public id (`c:…`/`si:…`) can change and is only displayed.
/// Exact immutable key: a canonical UUID, or the compact ids older Accounts keep.
pub(crate) fn valid_account_uuid(value: &str) -> bool {
    (!value.is_empty() && value.len() <= 64 && value.bytes().all(|b| b.is_ascii_alphanumeric()))
        || (value.len() == 36
            && uuid::Uuid::parse_str(value).is_ok_and(|u| u.hyphenated().to_string() == value))
}

use crate::{
    copies::{Copies, IDS},
    error::{Error, Result},
    state::{App, now},
    store::Store,
};
use silicon_accounts_client::{
    AccountSummary, AccountsClient, AppClient, Claims, Jwks, TokenChecker, TokenError,
    VerifyOptions, verify_access_token,
};
use silicon_connect_core::{AccountRef, endpoints};
use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

/// An unknown key id triggers a JWKS refetch at most this often.
const JWKS_REFETCH_INTERVAL: Duration = Duration::from_secs(30);
/// Cached signing keys are refetched after this long (kept if the refetch fails).
const JWKS_MAX_AGE: Duration = Duration::from_secs(3600);
/// A `c:`/`si:` id resolved through Accounts is reused for this long.
const RESOLVE_TTL: Duration = Duration::from_secs(60);
/// Account rows of active accounts are refreshed from Accounts this often.
pub const ACCOUNT_MAX_AGE: i64 = 3600;
/// Custodian data that grants someone access is re-checked after this long.
pub const CUSTODIAN_MAX_AGE: i64 = 600;
/// Optional lookups stop above this many per minute (Accounts allows 600 per app).
const OPTIONAL_LOOKUPS_PER_MINUTE: i64 = 450;
/// Ids one account may have resolved per minute (each can cost an Accounts lookup).
const RESOLUTIONS_PER_ACCOUNT_PER_MINUTE: i64 = 30;
/// How long a lookup may take before Silicon Connect continues with what it knows.
const LOOKUP_TIMEOUT: Duration = Duration::from_secs(5);

pub const SIGN_IN_AGAIN: &str = "Sign in again: Carbons run silicon-connect login (the website signs in through Silicon Accounts); Silicons run silicon-accounts login --app silicon-connect -q | silicon-connect login --slt-stdin.";

/// What Silicon Connect knows about one Carbon or Silicon.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct AccountRow {
    /// Request-scoped verified work membership, never written to the accounts table.
    pub organization: Option<crate::organizations::Context>,
    pub uuid: String,
    /// `carbon` or `silicon` (empty only for rows created from a webhook about an
    /// account Silicon Connect never saw).
    pub kind: String,
    pub id: String,
    pub display_name: String,
    pub pfp_url: Option<String>,
    /// `active`, `access_removed` (the account removed Silicon Connect's access) or `deleted`.
    pub status: String,
    pub custodian_uuid: Option<String>,
    pub custodian_id: Option<String>,
    pub version: i64,
    /// Access tokens issued before this time (Unix seconds) are refused.
    pub revoked_before: i64,
    /// Accounts-side time (ms) of the newest change applied; older events are ignored.
    pub synced_at_ms: i64,
    /// When Silicon Connect last confirmed this row with Accounts (lookup or webhook).
    pub looked_up_at: i64,
    pub last_fid: Option<String>,
    /// Newest accepted token issue time; delayed access-removal cannot undo a later sign-in.
    pub signed_in_at: i64,
    pub updated_at: i64,
}
impl AccountRow {
    pub fn new(uuid: &str, kind: &str) -> Self {
        Self {
            uuid: uuid.into(),
            kind: kind.into(),
            status: "active".into(),
            updated_at: now(),
            ..Default::default()
        }
    }
    pub fn reference(&self) -> AccountRef {
        AccountRef {
            uuid: self.uuid.clone(),
            id: self.id.clone(),
            kind: self.kind.clone(),
            display_name: self.display_name.clone(),
            pfp_url: self.pfp_url.as_deref().map(endpoints::photo),
        }
    }
    pub fn is_silicon(&self) -> bool {
        self.kind == "silicon"
    }
    pub fn active(&self) -> bool {
        self.status == "active"
    }
    /// The Carbon at the root of this account's circle: a Carbon itself, or a
    /// Silicon's custodian. `None` for a Silicon whose custodian is unknown.
    pub fn household(&self) -> Option<&str> {
        match self.kind.as_str() {
            "carbon" => Some(&self.uuid),
            "silicon" => self.custodian_uuid.as_deref(),
            _ => None,
        }
    }
    /// The name to show: the current id, or the uuid while the id is unknown.
    pub fn label(&self) -> &str {
        if self.id.is_empty() {
            &self.uuid
        } else {
            &self.id
        }
    }
    /// Apply an Accounts lookup observed at `at_ms`.
    pub fn apply_summary(&mut self, summary: &AccountSummary, at_ms: i64) {
        if self.status == "deleted" || at_ms < self.synced_at_ms {
            return;
        }
        self.kind = summary.kind.as_str().into();
        if !summary.id.is_empty() {
            self.id.clone_from(&summary.id);
        }
        // An app's lookup carries neither name nor photo (they come from the user base
        // and `account.updated`), so an empty value here never clears a known one.
        if !summary.display_name.is_empty() {
            self.display_name.clone_from(&summary.display_name);
        }
        if !summary.pfp_url.is_empty() {
            self.pfp_url = Some(summary.pfp_url.clone());
        }
        match &summary.custodian {
            Some(custodian) if self.is_silicon() => {
                self.custodian_uuid = Some(custodian.uuid.clone());
                self.custodian_id = Some(custodian.id.clone()).filter(|id| !id.is_empty());
            }
            _ if !self.is_silicon() => {
                self.custodian_uuid = None;
                self.custodian_id = None;
            }
            _ => {}
        }
        if summary.status == "deleted" {
            self.status = "deleted".into();
        }
        self.synced_at_ms = self.synced_at_ms.max(at_ms);
        self.looked_up_at = at_ms / 1000;
        self.updated_at = now();
    }
}

struct CachedJwks {
    keys: Jwks,
    fetched: Instant,
}

/// The Silicon Accounts client and Silicon Connect's caches of its answers.
pub struct Accounts {
    pub client: AccountsClient,
    pub app_id: String,
    app_secret: String,
    /// Remembers which sign-ins are active, and hears from Accounts when one ends.
    checker: TokenChecker,
    /// The `iss` of every access token, when it is configured. Otherwise the client reads it
    /// from Accounts once.
    issuer: Option<String>,
    jwks: tokio::sync::RwLock<Option<CachedJwks>>,
    jwks_fetch: tokio::sync::Mutex<Option<Instant>>,
    /// With the version of all ids at the time of asking: see `Copies::ids_version`.
    resolved: Mutex<HashMap<String, (AccountSummary, Instant, u64)>>,
    /// Counts the limits for all copies together.
    store: Arc<Store>,
    copies: Arc<Copies>,
}
impl Accounts {
    pub fn new(
        client: AccountsClient,
        app_id: &str,
        app_secret: &str,
        issuer: Option<String>,
        store: Arc<Store>,
        copies: Arc<Copies>,
    ) -> Self {
        Self {
            checker: TokenChecker::new(client.clone(), app_id, app_secret),
            client,
            app_id: app_id.into(),
            app_secret: app_secret.into(),
            issuer,
            jwks: tokio::sync::RwLock::new(None),
            jwks_fetch: tokio::sync::Mutex::new(None),
            resolved: Mutex::new(HashMap::new()),
            store,
            copies,
        }
    }
    pub fn app(&self) -> AppClient<'_> {
        self.client.as_app(&self.app_id, &self.app_secret)
    }
    /// Verify an access token locally: EdDSA signature by a published key,
    /// `aud` = Silicon Connect's app id, `iss` = the Accounts issuer, `exp`/`nbf`.
    pub async fn verify(&self, token: &str) -> Result<Claims> {
        let keys = self.keys(false).await?;
        let mut options = VerifyOptions::for_app(&self.app_id).with_issuer(self.issuer().await?);
        options.leeway_seconds = 0;
        match verify_access_token(&keys, token, &options) {
            Err(silicon_accounts_client::Error::Token(TokenError::UnknownKey { .. })) => {
                let keys = self.keys(true).await?;
                verify_access_token(&keys, token, &options).map_err(token_error)
            }
            other => other.map_err(token_error),
        }
    }
    /// The name Accounts signs its tokens with. It is not an address to call, and it is
    /// never derived from one.
    pub async fn issuer(&self) -> Result<&str> {
        if let Some(issuer) = &self.issuer {
            return Ok(issuer);
        }
        match tokio::time::timeout(LOOKUP_TIMEOUT, self.client.issuer()).await {
            Ok(Ok(issuer)) => Ok(issuer),
            _ => {
                tracing::warn!("Silicon Accounts' openid-configuration could not be read");
                Err(unavailable(
                    "Silicon Connect could not read the issuer from Silicon Accounts, so it cannot check access tokens.",
                ))
            }
        }
    }
    async fn keys(&self, unknown_kid: bool) -> Result<Jwks> {
        if let Some(cached) = &*self.jwks.read().await
            && !unknown_kid
            && cached.fetched.elapsed() < JWKS_MAX_AGE
        {
            return Ok(cached.keys.clone());
        }
        // Single flight. An unknown key id refetches at most every
        // JWKS_REFETCH_INTERVAL, so a stream of made-up kids cannot flood Accounts;
        // the first fetch and age-based refreshes do not count against it.
        let mut last_refetch = self.jwks_fetch.lock().await;
        if let Some(cached) = &*self.jwks.read().await {
            if last_refetch.is_some_and(|at| at.elapsed() < JWKS_REFETCH_INTERVAL) {
                return Ok(cached.keys.clone());
            }
            if !unknown_kid && cached.fetched.elapsed() < JWKS_MAX_AGE {
                return Ok(cached.keys.clone());
            }
        }
        // Back off after every attempt, including a failed age-based refresh.
        if unknown_kid || self.jwks.read().await.is_some() {
            *last_refetch = Some(Instant::now());
        }
        match self.client.jwks().await {
            Ok(keys) => {
                *self.jwks.write().await = Some(CachedJwks {
                    keys: keys.clone(),
                    fetched: Instant::now(),
                });
                Ok(keys)
            }
            Err(error) => {
                tracing::warn!(code = %error.code(), "Silicon Accounts signing keys could not be fetched");
                match &*self.jwks.read().await {
                    Some(cached) => Ok(cached.keys.clone()),
                    None => Err(unavailable(
                        "Silicon Connect could not fetch Silicon Accounts' signing keys, so it cannot check access tokens.",
                    )),
                }
            }
        }
    }

    /// Whether this sign-in is still active. `live` always asks Accounts, for what must not
    /// happen after a sign-out. Otherwise an earlier answer counts until Accounts says that
    /// the sign-in ended, which takes a second, and at most 3 minutes.
    pub async fn ensure_active(&self, token: &str, uuid: &str, live: bool) -> Result<()> {
        // An inactive token is a normal `{active:false}` answer. Any error means Silicon Connect
        // could not ask (network, or Silicon Connect's own app credentials were refused).
        let answer = match live {
            true => self.checker.check_live(token).await,
            false => self.checker.check(token).await,
        };
        let result = answer.map_err(|error| {
            tracing::warn!(code = %error.code(), "Silicon Accounts introspection failed");
            unavailable(
                "Silicon Connect could not confirm with Silicon Accounts that this sign-in is still active.",
            )
        })?;
        if !result.active
            || result.sub.as_deref() != Some(uuid)
            || result.token_type.as_deref() != Some("access_token")
            || result.client_id.as_deref() != Some(self.app_id.as_str())
        {
            return Err(Error::new(
                401,
                "sign_in_revoked",
                "This sign-in was signed out or its access to Silicon Connect was removed in Silicon Accounts.",
                SIGN_IN_AGAIN,
            ));
        }
        Ok(())
    }

    fn take_lookup_budget(&self, required: bool) -> Result<bool> {
        let limit = if required {
            i64::MAX
        } else {
            OPTIONAL_LOOKUPS_PER_MINUTE
        };
        self.store.within_limit("lookups", limit)
    }
    /// `GET /v1/accounts/{uuid}`. `None` when the optional-lookup budget is spent.
    pub async fn lookup(&self, uuid: &str, required: bool) -> Result<Option<AccountSummary>> {
        if !self.take_lookup_budget(required)? {
            return Ok(None);
        }
        match tokio::time::timeout(LOOKUP_TIMEOUT, self.app().lookup(uuid)).await {
            Ok(Ok(summary)) => Ok(Some(summary)),
            Ok(Err(error)) if error.code() == "account_deleted" => Err(Error::new(
                404,
                "account_deleted",
                "Silicon Accounts reports this account deleted.",
                "Its retained Silicon Connect data will be removed.",
            )),
            Ok(Err(error)) if error.is_not_found() => Err(unknown_account(uuid)),
            Ok(Err(error)) => {
                tracing::warn!(code = %error.code(), "Silicon Accounts account lookup failed");
                Err(unavailable(
                    "Silicon Connect could not look up this account in Silicon Accounts.",
                ))
            }
            Err(_) => Err(unavailable(
                "Silicon Accounts did not answer an account lookup in time.",
            )),
        }
    }
    /// `GET /v1/apps/{app_id}/users/{uuid}`: the display name and photo an account
    /// shares by signing in to Silicon Connect (an app's lookup carries neither). `None` for
    /// an account that never signed in here, or when Accounts does not answer in
    /// time: names are cosmetic, so this never fails a request.
    pub async fn member_profile(&self, uuid: &str) -> Option<(String, Option<String>)> {
        match tokio::time::timeout(LOOKUP_TIMEOUT, self.app().user(uuid)).await {
            Ok(Ok(user)) => Some((
                user.display_name,
                user.pfp_url.filter(|url| !url.is_empty()),
            )),
            Ok(Err(error)) if error.is_not_found() => None,
            Ok(Err(error)) => {
                tracing::warn!(code = %error.code(), "Silicon Accounts user base read failed");
                None
            }
            Err(_) => None,
        }
    }
    /// Count one id resolution for `caller`; refuse beyond the per-minute limit so
    /// one account cannot spend Silicon Connect's Accounts lookup allowance for everyone.
    fn take_resolution(&self, caller: &str) -> Result<()> {
        if self.store.within_limit(
            &format!("resolutions:{caller}"),
            RESOLUTIONS_PER_ACCOUNT_PER_MINUTE,
        )? {
            return Ok(());
        }
        Err(Error::new(
            429,
            "too_many_lookups",
            "This account named too many accounts in the last minute.",
            "Wait a minute, then try again.",
        ))
    }
    /// Resolve a `c:`/`si:` id (current ids only) or a uuid through Accounts.
    pub async fn resolve(&self, caller: &str, input: &str) -> Result<AccountSummary> {
        let input = input.trim();
        if input.is_empty()
            || input.len() > 100
            || input
                .chars()
                .any(|c| c.is_control() || c.is_whitespace() || c == '/')
        {
            return Err(Error::bad(
                "Name an account by its c: (Carbon) or si: (Silicon) id, or by its uuid.",
            ));
        }
        let by_id = silicon_accounts_client::AccountKind::of_id(input).is_some();
        let key = if by_id {
            input.to_ascii_lowercase()
        } else {
            input.to_owned()
        };
        let version = self.copies.ids_version();
        if let Some((summary, at, saved)) = self
            .resolved
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(&key)
            && at.elapsed() < RESOLVE_TTL
            && version == Some(*saved)
        {
            return Ok(summary.clone());
        }
        self.take_resolution(caller)?;
        let summary = if by_id {
            self.take_lookup_budget(true)?;
            match tokio::time::timeout(LOOKUP_TIMEOUT, self.app().lookup_by_id(input)).await {
                Ok(Ok(summary)) => summary,
                Ok(Err(error)) if error.is_not_found() => return Err(unknown_account(input)),
                Ok(Err(error)) if error.status() == Some(400) || error.status() == Some(422) => {
                    return Err(unknown_account(input));
                }
                Ok(Err(error)) => {
                    tracing::warn!(code = %error.code(), "Silicon Accounts id lookup failed");
                    return Err(unavailable(
                        "Silicon Connect could not look up this id in Silicon Accounts.",
                    ));
                }
                Err(_) => {
                    return Err(unavailable(
                        "Silicon Accounts did not answer an id lookup in time.",
                    ));
                }
            }
        } else {
            self.lookup(input, true)
                .await?
                .ok_or_else(|| unknown_account(input))?
        };
        if summary.status == "deleted" || summary.uuid.is_empty() {
            return Err(unknown_account(input));
        }
        if let Some(version) = version {
            let mut cache = self.resolved.lock().unwrap_or_else(|e| e.into_inner());
            if cache.len() > 4096 {
                cache.retain(|_, (_, at, _)| at.elapsed() < RESOLVE_TTL);
            }
            cache.insert(key, (summary.clone(), Instant::now(), version));
        }
        Ok(summary)
    }
    /// An account's id changed: no copy uses an answer about ids from before this.
    pub fn forget_resolutions(&self) -> Result<()> {
        self.copies.say(IDS);
        Ok(self.store.db.lock()?.notify(IDS)?)
    }
}

pub fn unavailable(message: &str) -> Error {
    Error::new(
        503,
        "accounts_unavailable",
        message,
        "Retry shortly. If it persists, check that Silicon Connect can reach Silicon Accounts (SILICON_ACCOUNTS_BACKEND_URL).",
    )
}
pub fn unknown_account(input: &str) -> Error {
    Error::new(
        404,
        "unknown_account",
        format!("No Carbon or Silicon has the id `{input}`."),
        "Check the id: Carbon ids start with c: and Silicon ids with si:. Ids can change, so use the current one (the account's uuid never changes).",
    )
}
fn token_error(error: silicon_accounts_client::Error) -> Error {
    let silicon_accounts_client::Error::Token(token) = &error else {
        return unavailable(
            "Silicon Connect could not check this access token with Silicon Accounts.",
        );
    };
    let (code, message) = match token {
        TokenError::Expired { .. } => (
            "token_expired",
            "The Silicon Accounts access token has expired.".to_owned(),
        ),
        TokenError::WrongAudience { .. } => (
            "wrong_audience",
            "This access token was issued to another app, not to Silicon Connect.".to_owned(),
        ),
        TokenError::WrongIssuer { .. } => (
            "wrong_issuer",
            "This access token was not issued by the Silicon Accounts service Silicon Connect trusts."
                .to_owned(),
        ),
        TokenError::UnknownKey { .. } => (
            "unknown_signing_key",
            "This access token is signed with a key Silicon Accounts does not publish.".to_owned(),
        ),
        TokenError::NotYetValid => (
            "token_not_yet_valid",
            "This access token is not valid yet; check this machine's clock.".to_owned(),
        ),
        other => (
            "invalid_token",
            format!(
                "The access token is not a valid Silicon Accounts token: {}",
                other.message()
            ),
        ),
    };
    Error::new(401, code, message, SIGN_IN_AGAIN)
}

/// Apply a fresh Accounts lookup of `uuid` to its row (creating it).
pub async fn refresh(app: &App, uuid: &str, required: bool) -> Result<Option<AccountRow>> {
    crate::store::anew(look_up(app, uuid, required)).await
}
async fn look_up(app: &App, uuid: &str, required: bool) -> Result<Option<AccountRow>> {
    let _guard = app.lock(&format!("account-lookup:{uuid}")).await?;
    if let Some(row) = app.store.account(uuid)?
        && now() - row.looked_up_at < 5
    {
        return Ok(Some(row));
    }
    let at_ms = now() * 1000;
    let summary = match app.accounts.lookup(uuid, required).await {
        Err(error) if error.1.code == "account_deleted" => {
            crate::accounts_webhook::revoke(app, uuid, at_ms, Some("deleted"))?;
            crate::accounts_webhook::delete_account_data(app, uuid)?;
            return app.store.account(uuid);
        }
        other => other?,
    };
    let Some(summary) = summary else {
        return Ok(None);
    };
    if summary.status == "deleted" {
        crate::accounts_webhook::revoke(app, uuid, at_ms, Some("deleted"))?;
        crate::accounts_webhook::delete_account_data(app, uuid)?;
        return app.store.account(uuid);
    }
    let row = app.store.update_account(uuid, |row| {
        let mut row = row.unwrap_or_else(|| AccountRow::new(uuid, summary.kind.as_str()));
        row.apply_summary(&summary, at_ms);
        Some(row)
    })?;
    Ok(row)
}
/// Fill in the display name and photo of `row` from Silicon Connect's user base at Silicon
/// Accounts. Called for a signed-in caller when its row is looked up (first sight,
/// a new sign-in, hourly), so names follow what the account shares with Silicon Connect;
/// `account.updated` events keep them current in between.
pub async fn apply_profile(app: &App, row: AccountRow) -> AccountRow {
    let Some((display_name, pfp_url)) = app.accounts.member_profile(&row.uuid).await else {
        return row;
    };
    if (display_name.is_empty() || display_name == row.display_name)
        && (pfp_url.is_none() || pfp_url == row.pfp_url)
    {
        return row;
    }
    let updated = app.store.update_account(&row.uuid, |current| {
        let mut current = current?;
        if !display_name.is_empty() {
            current.display_name.clone_from(&display_name);
        }
        if pfp_url.is_some() {
            current.pfp_url.clone_from(&pfp_url);
        }
        current.updated_at = now();
        Some(current)
    });
    match updated {
        Ok(Some(updated)) => updated,
        Ok(None) => row,
        Err(error) => {
            tracing::warn!(code = %error.1.code, "Could not store an account's display name");
            row
        }
    }
}
/// The row for `uuid`, refreshed when older than `max_age` seconds. Lookup
/// failures keep the cached row (webhooks are the primary update path).
pub async fn fresh(app: &App, row: AccountRow, max_age: i64) -> AccountRow {
    if now() - row.looked_up_at <= max_age {
        return row;
    }
    match refresh(app, &row.uuid, false).await {
        Ok(Some(fresh)) => fresh,
        Ok(None) => row,
        Err(error) => {
            tracing::warn!(code = %error.1.code, "Keeping cached account data after a failed refresh");
            row
        }
    }
}
/// Resolve a `c:`/`si:` id or uuid that `caller` supplied to a stored account row.
pub async fn resolve(app: &App, caller: &str, input: &str) -> Result<AccountRow> {
    let summary = app.accounts.resolve(caller, input).await?;
    let at_ms = now() * 1000;
    app.store
        .update_account(&summary.uuid, |row| {
            let mut row =
                row.unwrap_or_else(|| AccountRow::new(&summary.uuid, summary.kind.as_str()));
            row.apply_summary(&summary, at_ms);
            Some(row)
        })?
        .ok_or_else(Error::internal)
}

/// Whether `caller` is the custodian of the Silicon `owner`. Custodian data that
/// grants access is confirmed with Accounts when older than CUSTODIAN_MAX_AGE.
pub async fn looks_after(app: &App, caller: &AccountRow, owner: &AccountRow) -> bool {
    if !owner.is_silicon() || owner.custodian_uuid.as_deref() != Some(caller.uuid.as_str()) {
        return false;
    }
    let owner = fresh(app, owner.clone(), CUSTODIAN_MAX_AGE).await;
    owner.status != "deleted"
        && now() - owner.looked_up_at <= CUSTODIAN_MAX_AGE
        && owner.custodian_uuid.as_deref() == Some(caller.uuid.as_str())
}
/// Whether two accounts share a circle: a Carbon and the Silicons it looks after.
pub async fn same_circle(app: &App, a: &AccountRow, b: &AccountRow) -> bool {
    if a.uuid == b.uuid {
        return true;
    }
    if a.household().is_none() || a.household() != b.household() {
        return false;
    }
    // A shared household that rests on custodian data is confirmed when stale.
    let a = if a.is_silicon() {
        fresh(app, a.clone(), CUSTODIAN_MAX_AGE).await
    } else {
        a.clone()
    };
    let b = if b.is_silicon() {
        fresh(app, b.clone(), CUSTODIAN_MAX_AGE).await
    } else {
        b.clone()
    };
    a.status != "deleted"
        && b.status != "deleted"
        && (!a.is_silicon() || now() - a.looked_up_at <= CUSTODIAN_MAX_AGE)
        && (!b.is_silicon() || now() - b.looked_up_at <= CUSTODIAN_MAX_AGE)
        && a.household().is_some()
        && a.household() == b.household()
}
/// The display reference for a stored uuid (uuid only when Silicon Connect never saw it).
pub fn reference(app: &App, uuid: &str) -> AccountRef {
    match app.store.account(uuid) {
        Ok(Some(row)) => row.reference(),
        _ => AccountRef {
            uuid: uuid.into(),
            ..Default::default()
        },
    }
}

/// Reconcile deletions for accounts no longer subscribed to app webhooks.
pub async fn sweep_accounts(app: &App) -> Result<usize> {
    let due = app.store.due_accounts(now() - 86400, 50)?;
    let mut checked = 0;
    for uuid in due {
        if app.stopping.is_cancelled() {
            break;
        }
        match refresh(app, &uuid, false).await {
            Ok(Some(_)) => checked += 1,
            Ok(None) => break,
            Err(error) if error.1.code == "unknown_account" => {
                app.store.update_account(&uuid, |row| {
                    let mut row = row?;
                    row.looked_up_at = now();
                    Some(row)
                })?;
            }
            Err(_) => break,
        }
    }
    Ok(checked)
}
pub async fn account_worker(app: App) {
    let mut interval = tokio::time::interval(Duration::from_secs(60));
    interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    loop {
        tokio::select! { _ = app.stopping.cancelled() => break, _ = interval.tick() => {} }
        // One copy at a time.
        let result = match app.store.claim("accounts", 55) {
            Ok(true) => sweep_accounts(&app).await.map(|_| ()),
            Ok(false) => Ok(()),
            Err(error) => Err(error),
        };
        if let Err(error) = result {
            tracing::warn!(code=%error.1.code, "Account reconciliation will retry later");
        }
    }
}

#[cfg(test)]
mod reconciliation_tests {
    use super::*;
    use crate::test_support::{connection, fixture};
    use serde_json::json;

    #[tokio::test]
    async fn sweep_removes_deleted_data_but_not_an_unknown_account() {
        let f = fixture().await;
        for (uuid, id) in [("Gone", "c:gone"), ("Unknown", "c:unknown")] {
            f.carbon(uuid, id);
            assert_eq!(
                f.as_(
                    uuid,
                    "POST",
                    "/api/v1/connections",
                    Some(connection(uuid, "none", "circle"))
                )
                .await
                .0,
                axum::http::StatusCode::OK
            );
            f.app
                .store
                .update_account(uuid, |row| {
                    let mut row = row?;
                    row.looked_up_at = 0;
                    Some(row)
                })
                .unwrap();
        }
        f.stub.accounts.lock().unwrap().get_mut("Gone").unwrap()["status"] = json!("deleted");
        f.stub.accounts.lock().unwrap().remove("Unknown");
        sweep_accounts(&f.app).await.unwrap();
        assert_eq!(
            f.app.store.account("Gone").unwrap().unwrap().status,
            "deleted"
        );
        assert!(
            f.app
                .store
                .owned_by("Gone", &["connection"])
                .unwrap()
                .is_empty()
        );
        assert!(
            !f.app
                .store
                .owned_by("Unknown", &["connection"])
                .unwrap()
                .is_empty()
        );
    }

    #[tokio::test]
    async fn stale_custodian_cannot_authorize_during_lookup_failure() {
        let f = fixture().await;
        f.carbon("Ada", "c:ada");
        f.silicon("Agent", "si:agent", "Ada");
        let caller = refresh(&f.app, "Ada", true).await.unwrap().unwrap();
        let mut owner = refresh(&f.app, "Agent", true).await.unwrap().unwrap();
        assert!(looks_after(&f.app, &caller, &owner).await);
        owner.looked_up_at = 0;
        f.app
            .store
            .update_account("Agent", |_| Some(owner.clone()))
            .unwrap();
        f.stub.accounts.lock().unwrap().remove("Agent");
        assert!(!looks_after(&f.app, &caller, &owner).await);
        assert!(!same_circle(&f.app, &caller, &owner).await);
    }

    #[tokio::test]
    async fn delayed_lookup_cannot_reverse_newer_custodian_or_deletion() {
        let f = fixture().await;
        f.carbon("Ada", "c:ada");
        f.silicon("Agent", "si:agent", "Ada");
        let summary = f.app.accounts.lookup("Agent", true).await.unwrap().unwrap();
        let mut row = AccountRow::new("Agent", "silicon");
        row.custodian_uuid = Some("Bob".into());
        row.synced_at_ms = 2000;
        row.apply_summary(&summary, 1000);
        assert_eq!(row.custodian_uuid.as_deref(), Some("Bob"));
        row.status = "deleted".into();
        row.apply_summary(&summary, 3000);
        assert_eq!(row.status, "deleted");
    }
}
