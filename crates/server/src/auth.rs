//! Every caller token is verified locally, and Silicon Accounts says whether its sign-in is
//! still active: see `Accounts::ensure_active`.
use crate::{
    accounts::{self, ACCOUNT_MAX_AGE, AccountRow, SIGN_IN_AGAIN},
    error::{Error, Result},
    state::{App, now},
};
use axum::{
    extract::FromRequestParts,
    http::{HeaderMap, header, request::Parts},
};
use silicon_accounts_client::{DEFAULT_WEBHOOK_TOLERANCE, verify_webhook_signature};
use std::sync::Arc;

pub const WEBSITE_TIMESTAMP: &str = "x-connect-timestamp";
pub const WEBSITE_SIGNATURE: &str = "x-connect-signature";

/// The verified caller of one request.
#[derive(Clone)]
pub struct Auth {
    /// Silicon Connect's row for the caller, refreshed as described in `accounts`.
    pub account: AccountRow,
    /// Token expiry (Unix seconds).
    pub expires_at: i64,
    /// The website's server sent this request, for the Carbon or Silicon signed in there.
    pub website: bool,
    token: Arc<str>,
}
impl Auth {
    pub fn uuid(&self) -> &str {
        &self.account.uuid
    }
    pub fn token(&self) -> &str {
        &self.token
    }
    /// An authority for stored work that runs without a request (host jobs, OAuth
    /// callbacks). It carries no token, so it cannot be introspected.
    pub fn for_row(account: AccountRow) -> Self {
        Self {
            account,
            expires_at: now(),
            website: false,
            token: Arc::from(""),
        }
    }
}

/// The caller of something that must not happen after a sign-out: Accounts is asked now.
pub struct Live(pub Auth);

impl FromRequestParts<App> for Auth {
    type Rejection = Error;
    async fn from_request_parts(parts: &mut Parts, app: &App) -> Result<Self> {
        authenticate(app, &parts.headers, false).await
    }
}
impl FromRequestParts<App> for Live {
    type Rejection = Error;
    async fn from_request_parts(parts: &mut Parts, app: &App) -> Result<Self> {
        authenticate(app, &parts.headers, true).await.map(Live)
    }
}

pub fn bearer(headers: &HeaderMap) -> Option<String> {
    let value = headers.get(header::AUTHORIZATION)?.to_str().ok()?;
    let (scheme, token) = value.split_once(' ')?;
    let token = token.trim();
    (scheme.eq_ignore_ascii_case("bearer") && !token.is_empty()).then(|| token.to_owned())
}
pub fn cookie(headers: &HeaderMap, name: &str) -> Option<String> {
    headers
        .get(header::COOKIE)?
        .to_str()
        .ok()?
        .split(';')
        .find_map(|s| {
            s.trim()
                .strip_prefix(&format!("{name}="))
                .map(str::to_owned)
        })
}
fn access_token(headers: &HeaderMap) -> Result<String> {
    if let Some(token) = bearer(headers) {
        if token.len() > 16 * 1024 {
            return Err(Error::new(
                401,
                "invalid_token",
                "The access token is too large to be a Silicon Accounts token.",
                SIGN_IN_AGAIN,
            ));
        }
        return Ok(token);
    }
    let scheme = headers
        .get(header::AUTHORIZATION)
        .and_then(|value| value.to_str().ok())
        .map(|value| value.split(' ').next().unwrap_or("").to_ascii_lowercase());
    if scheme.as_deref() == Some("proof") {
        return Err(Error::new(
            401,
            "proof_not_accepted",
            "Silicon Connect does not accept Silicon Accounts proofs from other apps yet; it accepts only access tokens issued to Silicon Connect.",
            "Send Authorization: Bearer <a Silicon Accounts access token for silicon-connect>. The scopes silicon-connect.connections.read and silicon-connect.tools.call are reserved for a later release.",
        ));
    }
    Err(Error::expired())
}

/// Whether the website's server signed this request. Tokens of the website and the CLI look
/// the same, but only that server shares the app secret with this one: the CLI is a public
/// client and has none. The website signs only tokens from its own sealed sessions, never
/// one that a caller hands it. Same scheme as the Accounts webhook, over the token.
fn from_website(app: &App, headers: &HeaderMap, token: &str) -> bool {
    let header = |name| headers.get(name).and_then(|value| value.to_str().ok());
    verify_webhook_signature(
        &app.config.app_secret,
        header(WEBSITE_TIMESTAMP).unwrap_or(""),
        header(WEBSITE_SIGNATURE).unwrap_or(""),
        token.as_bytes(),
        DEFAULT_WEBHOOK_TOLERANCE,
    )
    .is_ok()
}

/// Verify the request's access token and return the caller.
pub async fn authenticate(app: &App, headers: &HeaderMap, live: bool) -> Result<Auth> {
    let token = access_token(headers)?;
    let claims = app.accounts.verify(&token).await?;
    if !crate::accounts::valid_account_uuid(&claims.sub) {
        return Err(Error::new(
            401,
            "invalid_token",
            "The access token does not name a valid account.",
            SIGN_IN_AGAIN,
        ));
    }
    let kind = claims.kind.map(|kind| kind.as_str()).ok_or_else(|| {
        Error::new(
            401,
            "invalid_token",
            "The access token does not say whether it belongs to a Carbon or a Silicon.",
            SIGN_IN_AGAIN,
        )
    })?;
    let iat = claims.iat.unwrap_or(0);
    let previous = app.store.account(&claims.sub)?;
    if let Some(row) = &previous {
        if row.status == "deleted" {
            return Err(deleted());
        }
        if iat < row.revoked_before {
            return Err(signed_out());
        }
    }
    // Times are whole seconds: only Accounts knows whether a token from the second of a
    // sign-out was issued before it or after.
    let same_second = |row: &AccountRow| row.revoked_before > 0 && iat == row.revoked_before;
    let live = live || previous.as_ref().is_some_and(same_second);
    app.accounts
        .ensure_active(&token, &claims.sub, live)
        .await
        .map_err(|err| {
            if err.1.code == "sign_in_revoked" && previous.as_ref().is_some_and(same_second) {
                signed_out()
            } else {
                err
            }
        })?;
    let mut verdict = None;
    let mut lookup = false;
    let mut sign_in = |current: Option<AccountRow>| {
        lookup = current.is_none();
        let mut row = current.unwrap_or_else(|| AccountRow::new(&claims.sub, kind));
        if row.status == "deleted" {
            verdict = Some(deleted());
            return None;
        }
        if iat < row.revoked_before {
            verdict = Some(signed_out());
            return None;
        }
        // A token issued after access was removed means the account signed in again.
        row.status = "active".into();
        row.signed_in_at = row.signed_in_at.max(iat);
        row.kind = kind.into();
        if let Some(id) = claims.id.as_deref().filter(|id| !id.is_empty())
            && iat.saturating_mul(1000) >= row.synced_at_ms
        {
            row.id = id.into();
        }
        if claims.fid.is_some() && claims.fid != row.last_fid {
            // A new sign-in: confirm custodian and profile with Accounts.
            row.last_fid.clone_from(&claims.fid);
            lookup = true;
        }
        if now() - row.looked_up_at > ACCOUNT_MAX_AGE {
            lookup = true;
        }
        Some(row)
    };
    // Most requests change nothing, and then nothing is written.
    let row = match sign_in(previous.clone()) {
        same if same.is_some() && same == previous => same,
        _ => app.store.update_account(&claims.sub, sign_in)?,
    };
    if let Some(error) = verdict {
        return Err(error);
    }
    let mut account = row.ok_or_else(Error::internal)?;
    if lookup {
        match accounts::refresh(app, &account.uuid, false).await {
            // Lookups carry no name or photo; the caller shared them by signing in.
            Ok(Some(fresh)) => account = accounts::apply_profile(app, fresh).await,
            Ok(None) => {}
            Err(error) => {
                tracing::warn!(code = %error.1.code, "Continuing with token claims after a failed account lookup");
            }
        }
        if account.status == "deleted" {
            return Err(deleted());
        }
    }
    crate::organizations::populate(app, &mut account, &token).await?;
    Ok(Auth {
        account,
        expires_at: claims.exp,
        website: from_website(app, headers, &token),
        token: Arc::from(token),
    })
}

/// Revalidate work accepted earlier for `uuid` at `since` (Unix seconds): the
/// account must still exist and must not have been signed out or lost access
/// after the work was accepted. Times are whole seconds, so a revocation in the
/// same second as the work counts as after it (signing in again and retrying works).
pub fn for_account(app: &App, uuid: &str, since: i64) -> Result<Auth> {
    let account = app.store.account(uuid)?.ok_or_else(|| {
        Error::new(
            403,
            "access_changed",
            "The account that started this work is not known to Silicon Connect any more.",
            "Start the work again while signed in.",
        )
    })?;
    if !account.active() || account.revoked_before > 0 && account.revoked_before >= since {
        return Err(Error::new(
            403,
            "access_changed",
            "The account that started this work signed out or removed Silicon Connect's access after it started.",
            "Sign in again and start a new request.",
        ));
    }
    Ok(Auth::for_row(account))
}

fn deleted() -> Error {
    Error::new(
        401,
        "account_deleted",
        "This Silicon Accounts account was deleted.",
        "Use another account.",
    )
}
fn signed_out() -> Error {
    Error::new(
        401,
        "signed_out",
        "This sign-in ended: the account signed out everywhere, rotated its key or removed Silicon Connect's access after this token was issued.",
        SIGN_IN_AGAIN,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::{TestKey, fixture};
    use axum::http::StatusCode;
    use serde_json::{Value, json};
    use std::sync::atomic::Ordering;

    #[tokio::test]
    async fn canonical_account_uuids_survive_auth_custody_and_webhooks() {
        let f = fixture().await;
        let owner = "bd5d6e33-3eec-470f-9a28-2efb2c1ef1c9";
        let child = "3ab13a61-b343-40c1-ad13-54b1a071a10a";
        f.carbon(owner, "c:uuid-owner");
        f.silicon(child, "si:uuid-child", owner);
        let (status, body) = f.as_(child, "GET", "/api/v1/me", None).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(body["data"]["uuid"], child);
        assert_eq!(body["data"]["custodian"]["uuid"], owner);
        let (status, body) = f
            .as_(
                owner,
                "POST",
                "/api/v1/connections",
                Some(crate::test_support::connection(
                    "uuid-connection",
                    "none",
                    "circle",
                )),
            )
            .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(body["data"]["owner"]["uuid"], owner);
        let (status, body) = f.as_(child, "GET", "/api/v1/connections", None).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert!(body.to_string().contains("uuid-connection"));
        let (status, body) = f
            .webhook(&crate::test_support::event(
                "evt-uuid-delete",
                "account.deleted",
                &crate::test_support::at(0),
                json!({"uuid":owner,"kind":"carbon","id":"c:uuid-owner"}),
            ))
            .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        let (_, body) = f.as_(child, "GET", "/api/v1/connections", None).await;
        assert!(!body.to_string().contains("uuid-connection"));
    }

    #[tokio::test]
    async fn bearer_tokens_are_verified_locally_and_name_the_account() {
        let f = fixture().await;
        f.carbon("Ca1", "c:ada");
        f.silicon("Si1", "si:scout", "Ca1");
        let (status, body) = f.as_("Ca1", "GET", "/api/v1/me", None).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(body["data"]["uuid"], "Ca1");
        assert_eq!(body["data"]["id"], "c:ada");
        assert_eq!(body["data"]["kind"], "carbon");
        assert_eq!(body["data"]["display_name"], "ada");
        assert!(body["data"]["custodian"].is_null());
        let (status, body) = f.as_("Si1", "GET", "/api/v1/me", None).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(body["data"]["kind"], "silicon");
        assert_eq!(body["data"]["custodian"]["uuid"], "Ca1");
        assert_eq!(body["data"]["custodian"]["id"], "c:ada");
        // The JWKS was fetched once here and once by the token checker, and reused. Accounts
        // confirmed both access tokens.
        assert_eq!(f.stub.jwks_requests.load(Ordering::SeqCst), 2);
        assert_eq!(f.stub.introspections.load(Ordering::SeqCst), 2);
    }

    #[tokio::test]
    async fn names_and_photos_come_from_the_user_base_and_are_never_cleared_by_lookups() {
        let f = fixture().await;
        f.carbon("Ca1", "c:ada");
        f.member(
            "Ca1",
            "c:ada",
            "Ada Lovelace",
            Some("https://accounts.example/ada.png"),
        );
        f.carbon("Ca2", "c:grace");
        f.stub.users.lock().unwrap().remove("Ca2");
        // A sign-in reads the user base once: an app's lookup carries no name or photo.
        let (_, body) = f.as_("Ca1", "GET", "/api/v1/me", None).await;
        assert_eq!(body["data"]["display_name"], "Ada Lovelace", "{body}");
        assert_eq!(body["data"]["pfp_url"], "https://accounts.example/ada.png");
        assert_eq!(f.stub.user_reads.load(Ordering::SeqCst), 1);
        f.as_("Ca1", "GET", "/api/v1/me", None).await;
        assert_eq!(
            f.stub.user_reads.load(Ordering::SeqCst),
            1,
            "same sign-in: no new read"
        );
        // An account outside the user base keeps its id as its only name.
        let (status, body) = f.as_("Ca2", "GET", "/api/v1/me", None).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(body["data"]["display_name"], "");
        assert!(
            body["data"].get("pfp_url").is_none_or(Value::is_null),
            "{body}"
        );
        // A photo learned from account.updated survives the next lookup (which has none).
        let (status, _) = f
            .webhook(&crate::test_support::event(
                "evt-photo",
                "account.updated",
                &crate::test_support::at(0),
                json!({"uuid":"Ca2","membership_id":"silicon-connect:Ca2","changed":["display_name","pfp_url"],
                    "account":{"uuid":"Ca2","membership_id":"silicon-connect:Ca2","kind":"carbon","id":"c:grace",
                        "display_name":"Grace Hopper","pfp_url":"https://accounts.example/grace.png","version":3}}),
            ))
            .await;
        assert_eq!(status, StatusCode::OK);
        refresh_row_now(&f, "Ca2").await;
        let row = f.app.store.account("Ca2").unwrap().unwrap();
        assert_eq!(row.display_name, "Grace Hopper");
        assert_eq!(
            row.pfp_url.as_deref(),
            Some("https://accounts.example/grace.png")
        );
    }
    async fn refresh_row_now(f: &crate::test_support::Fixture, uuid: &str) {
        f.app
            .store
            .update_account(uuid, |row| {
                let mut row = row?;
                row.looked_up_at = 0;
                Some(row)
            })
            .unwrap();
        let fresh = accounts::refresh(&f.app, uuid, true)
            .await
            .unwrap()
            .unwrap();
        assert!(fresh.looked_up_at > 0);
    }

    #[tokio::test]
    async fn wrong_audience_issuer_expiry_signature_and_kind_are_refused() {
        let f = fixture().await;
        f.carbon("Ca1", "c:ada");
        let forged = TestKey::new("k1", 9).sign(&f.claims("Ca1"));
        let cases = [
            (
                f.token_with("Ca1", |c| c["aud"] = json!("briefcase")),
                "wrong_audience",
            ),
            (
                f.token_with("Ca1", |c| c["iss"] = json!("https://accounts.example")),
                "wrong_issuer",
            ),
            (
                f.token_with("Ca1", |c| {
                    c["exp"] = json!(now() - 3600);
                    c["iat"] = json!(now() - 7200);
                }),
                "token_expired",
            ),
            (forged, "invalid_token"),
            (
                f.token_with("Ca1", |c| c["kind"] = json!(null)),
                "invalid_token",
            ),
            (
                f.token_with("Ca1", |c| c["sub"] = json!("bad/uuid")),
                "invalid_token",
            ),
            ("not-a-jwt".to_owned(), "invalid_token"),
        ];
        for (token, code) in cases {
            let (status, body) = f
                .call("GET", "/api/v1/connections", Some(&token), None)
                .await;
            assert_eq!(status, StatusCode::UNAUTHORIZED, "{code}: {body}");
            assert_eq!(body["error"]["code"], code, "{body}");
            assert!(
                body["error"]["recovery"]
                    .as_str()
                    .unwrap()
                    .contains("silicon-connect login")
            );
        }
    }

    #[tokio::test]
    async fn an_accounts_of_your_own_names_its_issuer_itself() {
        let f = crate::test_support::fixture_with(|c| c.accounts_issuer = None).await;
        *f.stub.issuer.lock().unwrap() = None;
        f.carbon("Ca1", "c:ada");
        let named = f.token_with("Ca1", |c| c["iss"] = json!("https://accounts.own.example"));
        // Until Accounts says who it is no token passes, and discovery still answers.
        let (status, _) = f
            .call("GET", "/api/v1/connections", Some(&named), None)
            .await;
        assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
        let (status, body) = f.call("GET", "/api/v1/discovery", None, None).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(body["data"]["accounts_url"], "");

        let refused = f.stub.issuer_reads.load(Ordering::SeqCst);
        *f.stub.issuer.lock().unwrap() = Some("https://accounts.own.example".into());
        let (status, body) = f
            .call("GET", "/api/v1/connections", Some(&named), None)
            .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        // The address it is called at is not its name.
        let (status, body) = f.as_("Ca1", "GET", "/api/v1/connections", None).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED);
        assert_eq!(body["error"]["code"], "wrong_issuer");
        let (_, body) = f.call("GET", "/api/v1/discovery", None, None).await;
        assert_eq!(body["data"]["accounts_url"], "https://accounts.own.example");
        assert_eq!(
            f.stub.issuer_reads.load(Ordering::SeqCst),
            refused + 1,
            "read once after it answered"
        );
    }

    #[tokio::test]
    async fn unknown_key_ids_refetch_the_jwks_at_most_every_thirty_seconds() {
        let f = fixture().await;
        f.carbon("Ca1", "c:ada");
        assert_eq!(
            f.as_("Ca1", "GET", "/api/v1/me", None).await.0,
            StatusCode::OK
        );
        // The token checker reads the keys again after 30 seconds at the earliest.
        tokio::time::pause();
        tokio::time::advance(std::time::Duration::from_secs(31)).await;
        tokio::time::resume();
        // Accounts rotates to a new key: the first token signed with it refetches.
        let rotated = TestKey::new("k2", 11);
        f.stub.keys.lock().unwrap().push(rotated.jwk());
        let token = rotated.sign(&f.claims("Ca1"));
        let (status, body) = f.call("GET", "/api/v1/me", Some(&token), None).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(f.stub.jwks_requests.load(Ordering::SeqCst), 4);
        // A flood of unknown kids within the interval does not reach Accounts.
        for seed in 20..25 {
            let token = TestKey::new(&format!("forged-{seed}"), seed).sign(&f.claims("Ca1"));
            let (status, body) = f.call("GET", "/api/v1/me", Some(&token), None).await;
            assert_eq!(status, StatusCode::UNAUTHORIZED);
            assert_eq!(body["error"]["code"], "unknown_signing_key");
        }
        assert_eq!(f.stub.jwks_requests.load(Ordering::SeqCst), 4);
    }

    #[tokio::test]
    async fn only_bearer_access_tokens_are_accepted() {
        let f = fixture().await;
        for (header, code) in [
            (None, "authentication_required"),
            (Some("Proof sap_fixture"), "proof_not_accepted"),
            (
                Some("Basic bWNwb3J0OnNlY3JldA=="),
                "authentication_required",
            ),
            (Some("Bearer "), "authentication_required"),
        ] {
            let mut request = axum::http::Request::get("/api/v1/connections");
            if let Some(header) = header {
                request = request.header("authorization", header);
            }
            use tower::ServiceExt;
            let response = crate::router(f.app.clone())
                .oneshot(request.body(axum::body::Body::empty()).unwrap())
                .await
                .unwrap();
            assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
            let body: serde_json::Value = serde_json::from_slice(
                &axum::body::to_bytes(response.into_body(), 4096)
                    .await
                    .unwrap(),
            )
            .unwrap();
            assert_eq!(body["error"]["code"], code, "{header:?}");
        }
    }

    #[tokio::test]
    async fn revocation_refuses_older_tokens_until_the_account_signs_in_again() {
        let f = fixture().await;
        f.carbon("Ca1", "c:ada");
        let old = f.token_with("Ca1", |c| c["iat"] = json!(now() - 120));
        assert_eq!(
            f.call("GET", "/api/v1/me", Some(&old), None).await.0,
            StatusCode::OK
        );
        crate::accounts_webhook::revoke(&f.app, "Ca1", (now() - 60) * 1000, Some("access_removed"))
            .unwrap();
        let (status, body) = f.call("GET", "/api/v1/me", Some(&old), None).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED);
        assert_eq!(body["error"]["code"], "signed_out");
        // A token issued after the revocation is a new sign-in: access returns.
        assert_eq!(
            f.as_("Ca1", "GET", "/api/v1/me", None).await.0,
            StatusCode::OK
        );
        assert_eq!(
            f.app.store.account("Ca1").unwrap().unwrap().status,
            "active"
        );
        // Delivery retries may arrive after that new sign-in. The older removal
        // still rejects old tokens but cannot freeze work owned by the account.
        crate::accounts_webhook::revoke(&f.app, "Ca1", (now() - 60) * 1000, Some("access_removed"))
            .unwrap();
        assert!(f.app.store.account("Ca1").unwrap().unwrap().active());
        // Deleted accounts never authenticate again.
        crate::accounts_webhook::revoke(&f.app, "Ca1", now() * 1000, Some("deleted")).unwrap();
        let fresh = f.token_with("Ca1", |c| c["iat"] = json!(now() + 5));
        let (status, body) = f.call("GET", "/api/v1/me", Some(&fresh), None).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED);
        assert_eq!(body["error"]["code"], "account_deleted");
    }

    #[tokio::test]
    async fn a_token_from_the_second_of_a_revocation_is_settled_by_introspection() {
        let f = fixture().await;
        f.carbon("Ca1", "c:ada");
        let second = now() - 30;
        let before = f.token_with("Ca1", |c| c["iat"] = json!(second));
        let after = f.token_with("Ca1", |c| c["iat"] = json!(second));
        assert_eq!(
            f.call("GET", "/api/v1/me", Some(&before), None).await.0,
            StatusCode::OK
        );
        // An STK rotation half a second after `before` was issued, in the same second.
        crate::accounts_webhook::revoke(&f.app, "Ca1", second * 1000 + 500, None).unwrap();
        f.stub.inactive.lock().unwrap().insert(before.clone());
        let introspections = f.stub.introspections.load(Ordering::SeqCst);
        let (status, body) = f
            .call("GET", "/api/v1/connections", Some(&before), None)
            .await;
        assert_eq!(status, StatusCode::UNAUTHORIZED, "{body}");
        assert_eq!(body["error"]["code"], "signed_out");
        // A new sign-in in that same second is confirmed active and accepted.
        let (status, body) = f
            .call("GET", "/api/v1/connections", Some(&after), None)
            .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(
            f.stub.introspections.load(Ordering::SeqCst),
            introspections + 2
        );
        // Older tokens are rejected locally, and a new token receives a live check.
        let older = f.token_with("Ca1", |c| c["iat"] = json!(second - 1));
        assert_eq!(
            f.call("GET", "/api/v1/me", Some(&older), None).await.0,
            StatusCode::UNAUTHORIZED
        );
        assert_eq!(
            f.as_("Ca1", "GET", "/api/v1/me", None).await.0,
            StatusCode::OK
        );
        assert_eq!(
            f.stub.introspections.load(Ordering::SeqCst),
            introspections + 3
        );
        // Work accepted in the second of a revocation counts as accepted before it.
        assert_eq!(
            for_account(&f.app, "Ca1", second).err().unwrap().1.code,
            "access_changed"
        );
        assert!(for_account(&f.app, "Ca1", second + 1).is_ok());
    }

    #[tokio::test]
    async fn changes_ask_accounts_each_time_and_reads_remember_the_answer() {
        let f = fixture().await;
        f.carbon("Ca1", "c:ada");
        let token = f.token("Ca1");
        let (status, body) = f
            .call(
                "POST",
                "/api/v1/hosts",
                Some(&token),
                Some(json!({"name":"mac"})),
            )
            .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(f.stub.introspections.load(Ordering::SeqCst), 1);
        let (status, _) = f
            .call(
                "POST",
                "/api/v1/hosts",
                Some(&token),
                Some(json!({"name":"mac-2"})),
            )
            .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(
            f.stub.introspections.load(Ordering::SeqCst),
            2,
            "each change is checked"
        );
        // A read uses the answer from just now.
        assert_eq!(
            f.call("GET", "/api/v1/hosts", Some(&token), None).await.0,
            StatusCode::OK
        );
        assert_eq!(f.stub.introspections.load(Ordering::SeqCst), 2);
        // Accounts says the sign-in ended: changes are refused at once, and then reads too.
        f.stub.inactive.lock().unwrap().insert(token.clone());
        let (status, body) = f
            .call(
                "POST",
                "/api/v1/hosts",
                Some(&token),
                Some(json!({"name":"mac-3"})),
            )
            .await;
        assert_eq!(status, StatusCode::UNAUTHORIZED);
        assert_eq!(body["error"]["code"], "sign_in_revoked");
        assert_eq!(
            f.call("GET", "/api/v1/connections", Some(&token), None)
                .await
                .0,
            StatusCode::UNAUTHORIZED
        );
    }

    #[tokio::test]
    async fn deferred_work_is_refused_after_a_later_revocation() {
        let f = fixture().await;
        f.carbon("Ca1", "c:ada");
        f.auth("Ca1").await;
        let started = now() - 30;
        assert!(for_account(&f.app, "Ca1", started).is_ok());
        crate::accounts_webhook::revoke(&f.app, "Ca1", (now() - 10) * 1000, None).unwrap();
        assert_eq!(
            for_account(&f.app, "Ca1", started).err().unwrap().1.code,
            "access_changed"
        );
        assert!(for_account(&f.app, "Ca1", now()).is_ok());
        assert!(for_account(&f.app, "unknown", now()).is_err());
    }
}
