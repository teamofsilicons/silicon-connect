//! Connections, who may use and manage them, and their provider accounts.
//!
//! Access: the owner; the custodian of a Silicon owner (manages, never acts as
//! the Silicon); the owner's circle when visibility is `circle`; and whoever has a
//! grant. A connection of an organization or team is managed by its admins, used by
//! the whole group when its visibility names the group, and otherwise by the
//! accounts, teams and organization that have a grant. A grant can be limited to
//! named tools (`scope`) or make its holder a manager.
use crate::{
    accounts::{self, AccountRow},
    auth::{Auth, Live},
    error::{Error, Result},
    organizations::{is_group, org_of},
    state::{App, hash, now},
    store::{Ahead, ENV},
};
use axum::{
    Json,
    extract::{Path, Query, State},
};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use silicon_connect_core::*;
use std::{
    cmp::Reverse,
    collections::{BTreeMap, BTreeSet},
};

/// Stored connection. `other` keeps unknown fields verbatim; never shown.
#[derive(Clone, Default, Serialize, Deserialize)]
pub struct ConnectionRecord {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub owner_uuid: String,
    pub transport: String,
    #[serde(default)]
    pub url: Option<String>,
    #[serde(default)]
    pub host_id: Option<String>,
    #[serde(default)]
    pub command: Option<String>,
    #[serde(default)]
    pub args: Vec<String>,
    pub auth_mode: String,
    pub visibility: String,
    /// The account that created it (the owner may be an organization or team).
    #[serde(default)]
    pub created_by: String,
    /// The service it was made for (see `services::of`).
    #[serde(default)]
    pub service: Option<String>,
    pub created_at: i64,
    pub updated_at: i64,
    pub version: i64,
    #[serde(flatten)]
    pub other: Map<String, Value>,
}
impl ConnectionRecord {
    pub fn save(&self, app: &App, expected: Option<i64>) -> Result<()> {
        app.store.put(
            "connection",
            &self.id,
            ENV,
            &self.owner_uuid,
            &self.owner_uuid,
            Some(&self.name),
            self,
            expected,
        )
    }
}
#[derive(Clone, Default, Serialize, Deserialize)]
pub struct GrantRecord {
    pub connection_id: String,
    /// An account's uuid, `team:{org}/{team}` or `organization:{org}`.
    #[serde(default)]
    pub account_uuid: String,
    /// The team's or organization's name when it was added.
    #[serde(default)]
    pub group_name: String,
    /// `manage`, or anything else for use.
    #[serde(default)]
    pub role: String,
    /// `None`: every enabled tool. `group:{id}` is a permission of the service.
    #[serde(default)]
    pub tools: Option<Vec<String>>,
    #[serde(default)]
    pub created_at: i64,
    /// Who added it (`None`: not recorded).
    #[serde(default)]
    pub created_by: Option<String>,
    #[serde(flatten)]
    pub other: Map<String, Value>,
}
#[derive(Clone, Default, Serialize, Deserialize)]
pub struct PolicyRecord {
    pub connection_id: String,
    #[serde(default)]
    pub tool: String,
    /// `None`: the whole connection.
    #[serde(default)]
    pub account_uuid: Option<String>,
    #[serde(default)]
    pub enabled: bool,
    #[serde(flatten)]
    pub other: Map<String, Value>,
}
#[derive(Clone, Serialize, Deserialize)]
pub struct ProviderGrant {
    pub connection_id: String,
    /// Whose provider account this is (the owner for shared, the caller for per-user).
    #[serde(default)]
    pub owner_uuid: String,
    /// The account that signed it in, and that it belongs to. Versions before 0.4.0 did
    /// not record it.
    #[serde(default)]
    pub connected_by: Option<String>,
    pub label: String,
    pub kind: String,
    pub secret: String,
    pub header_name: Option<String>,
    pub oauth: Option<Value>,
    #[serde(flatten)]
    pub other: Map<String, Value>,
}

impl ProviderGrant {
    fn made_by(&self, uuid: &str) -> bool {
        self.connected_by.as_deref() == Some(uuid)
    }
    /// Whether the account that made it has left: then nobody uses it any more.
    pub fn maker_left(&self, app: &App) -> Result<bool> {
        let maker = match &self.connected_by {
            Some(uuid) => app.store.account(uuid)?,
            None => None,
        };
        Ok(maker.is_some_and(|maker| !maker.active()))
    }
}

pub fn grant_key(connection: &str, account: &str) -> String {
    hash(&json!([connection, account]).to_string())
}
/// The provider account record for `account` on `connection`.
pub fn credential_key(connection: &str, account: &str) -> String {
    hash(&json!([connection, account]).to_string())
}
pub fn policy_key(connection: &str, tool: &str, account: Option<&str>) -> String {
    hash(&json!([connection, tool, account]).to_string())
}
/// Whose provider account runs `who`'s calls on `c`.
pub fn execution_account<'a>(c: &'a ConnectionRecord, who: &'a str) -> &'a str {
    if c.auth_mode == "shared" {
        &c.owner_uuid
    } else {
        who
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Access {
    Owner,
    /// The owner is a Silicon the caller looks after.
    Custodian,
    GroupMember,
    GroupManager,
    Circle,
    /// A grant with the `manage` role.
    Manager,
    Invited,
}
impl Access {
    pub fn manages(self) -> bool {
        self.owns() || self == Access::Manager
    }
    /// May also delete the connection and appoint managers.
    pub fn owns(self) -> bool {
        matches!(
            self,
            Access::Owner | Access::Custodian | Access::GroupManager
        )
    }
    pub fn as_str(self) -> &'static str {
        match self {
            Access::Owner => "owner",
            Access::Custodian => "custodian",
            Access::GroupMember => "group_member",
            Access::GroupManager => "group_manager",
            Access::Circle => "circle",
            Access::Manager => "manager",
            Access::Invited => "invited",
        }
    }
}
/// Why `who` may use `c`, if at all.
pub async fn access(app: &App, c: &ConnectionRecord, who: &AccountRow) -> Result<Option<Access>> {
    if c.owner_uuid.is_empty() || who.uuid.is_empty() || !who.active() {
        return Ok(None);
    }
    if is_group(&c.owner_uuid) {
        // Membership is read live with the caller's token: leaving the organization
        // ends every kind of access, including grants made to the account itself.
        let Some(ctx) = who
            .organization
            .as_ref()
            .filter(|ctx| ctx.belongs(&c.owner_uuid))
        else {
            return Ok(None);
        };
        let member = ctx.access(&c.owner_uuid);
        if member == Some(Access::GroupManager) {
            return Ok(member);
        }
        let granted = granted(app, c, who)?;
        if granted == Some(Access::Manager) || c.visibility != c.owner_uuid {
            return Ok(granted);
        }
        return Ok(member.or(granted));
    }
    if c.owner_uuid == who.uuid {
        return Ok(Some(Access::Owner));
    }
    let owner = app.store.account(&c.owner_uuid)?;
    if let Some(owner) = &owner {
        if accounts::looks_after(app, who, owner).await {
            return Ok(Some(Access::Custodian));
        }
        // An owner that removed Silicon Connect's access or was deleted freezes what it shares.
        if !owner.active() {
            return Ok(None);
        }
        let granted = granted(app, c, who)?;
        if granted != Some(Access::Manager)
            && c.visibility == "circle"
            && accounts::same_circle(app, who, owner).await
        {
            return Ok(Some(Access::Circle));
        }
        return Ok(granted);
    }
    granted(app, c, who)
}
/// Whom a grant that covers `who` can name: `who` and, inside an organization, its groups.
fn subjects<'a>(c: &ConnectionRecord, who: &'a AccountRow) -> Vec<&'a str> {
    let mut subjects = vec![who.uuid.as_str()];
    if is_group(&c.owner_uuid)
        && let Some(ctx) = &who.organization
    {
        let org = org_of(&c.owner_uuid);
        subjects.extend(
            ctx.groups
                .iter()
                .map(String::as_str)
                .filter(|group| org_of(group) == org),
        );
    }
    subjects
}
/// The grants that cover `who`.
fn grants_for(app: &App, c: &ConnectionRecord, who: &AccountRow) -> Result<Vec<GrantRecord>> {
    let mut out = Vec::new();
    for subject in subjects(c, who) {
        out.extend(
            app.store
                .get::<GrantRecord>("grant", &grant_key(&c.id, subject))?
                .filter(|g| g.account_uuid == subject && g.connection_id == c.id),
        );
    }
    Ok(out)
}
fn granted(app: &App, c: &ConnectionRecord, who: &AccountRow) -> Result<Option<Access>> {
    let grants = grants_for(app, c, who)?;
    Ok(if grants.iter().any(|g| g.role == "manage") {
        Some(Access::Manager)
    } else {
        (!grants.is_empty()).then_some(Access::Invited)
    })
}
/// The only tools `who` was approved for, or `None` when every enabled tool is.
pub fn scope(
    app: &App,
    c: &ConnectionRecord,
    who: &AccountRow,
    access: Access,
) -> Result<Option<BTreeSet<String>>> {
    if access != Access::Invited {
        return Ok(None);
    }
    let mut tools = Vec::new();
    for grant in grants_for(app, c, who)? {
        match grant.tools {
            Some(some) => tools.extend(some),
            None => return Ok(None),
        }
    }
    crate::services::expand(app, c, tools).map(Some)
}
/// The owner's tool switches, apart from who was approved for the tool.
pub fn tool_enabled(app: &App, c: &ConnectionRecord, who: &str, name: &str) -> Result<bool> {
    let global = app
        .store
        .get::<PolicyRecord>("policy", &policy_key(&c.id, name, None))?;
    let personal = app
        .store
        .get::<PolicyRecord>("policy", &policy_key(&c.id, name, Some(who)))?;
    Ok(!global.is_some_and(|p| !p.enabled) && !personal.is_some_and(|p| !p.enabled))
}
/// Fetch what `access` reads about `found`.
fn access_ahead(
    app: &App,
    ahead: &mut Ahead,
    who: &AccountRow,
    found: &[ConnectionRecord],
) -> Result<()> {
    let others = || found.iter().filter(|c| c.owner_uuid != who.uuid);
    let grants = others()
        .flat_map(|c| {
            (subjects(c, who).into_iter()).map(|subject| ("grant", grant_key(&c.id, subject)))
        })
        .collect();
    let owners = others()
        .filter(|c| !is_group(&c.owner_uuid))
        .map(|c| c.owner_uuid.clone());
    ahead.knows(who);
    app.store.fetch(ahead, grants)?;
    app.store.fetch_accounts(ahead, owners.collect())
}
/// The records that `account_status` reads about `c`.
fn status_keys(c: &ConnectionRecord, who: &str) -> Vec<(&'static str, String)> {
    let key = || credential_key(&c.id, execution_account(c, who));
    match &c.host_id {
        Some(host) => vec![("host", host.clone())],
        None if c.auth_mode == "none" => vec![],
        None => vec![("own_app", key()), ("credential", key())],
    }
}
/// The accounts that `account_status` names, once `status_keys` are in `ahead`.
fn status_accounts(
    app: &App,
    ahead: Ahead,
    who: &str,
    found: &[ConnectionRecord],
) -> Result<Ahead> {
    // Only what is in `ahead` is read here.
    let (ahead, uuids) = ahead.look(|| {
        let mut uuids = Vec::new();
        for c in found.iter().filter(|c| c.auth_mode != "none") {
            let owner = execution_account(c, who);
            uuids.push(owner.to_owned());
            if c.host_id.is_none()
                && let Some(g) =
                    (app.store).get::<ProviderGrant>("credential", &credential_key(&c.id, owner))?
            {
                uuids.extend(g.connected_by);
            }
        }
        Ok::<_, Error>(uuids)
    });
    let mut ahead = ahead;
    let mut uuids = uuids?;
    uuids.retain(|uuid| !is_group(uuid));
    app.store.fetch_accounts(&mut ahead, uuids)?;
    Ok(ahead)
}
/// What `who` may do with a connection right now.
pub struct Checked {
    pub connection: ConnectionRecord,
    /// The only tools it was approved for: see `scope`.
    pub approved: Option<BTreeSet<String>>,
    /// Whether the tool asked about is switched on.
    pub enabled: bool,
    /// Whether the provider account it would use is there.
    pub connected: bool,
    pub owner_active: bool,
}
impl Checked {
    /// Whether it may run `method`, with the `tool` that was asked about.
    pub fn permits(&self, method: &str, tool: Option<&str>) -> bool {
        self.enabled
            && match (&self.approved, tool) {
                (None, _) => true,
                (Some(tools), Some(tool)) => tools.contains(tool),
                // Approval for named tools does not cover resources, prompts or completion.
                (Some(_), None) => method == "tools/list",
            }
    }
}
/// Everything a call asks before it runs, read together.
pub async fn check(
    app: &App,
    who: &AccountRow,
    selector: &str,
    tool: Option<&str>,
) -> Result<Checked> {
    let found = app
        .store
        .called::<ConnectionRecord>("connection", selector)?;
    let mut ahead = Ahead::default();
    let mut keys = Vec::new();
    for c in &found {
        keys.extend(status_keys(c, &who.uuid));
        if let Some(tool) = tool {
            keys.push(("policy", policy_key(&c.id, tool, None)));
            keys.push(("policy", policy_key(&c.id, tool, Some(&who.uuid))));
        }
        if c.owner_uuid != who.uuid {
            let grants = subjects(c, who)
                .into_iter()
                .map(|s| ("grant", grant_key(&c.id, s)));
            keys.extend(grants);
        }
    }
    app.store.fetch(&mut ahead, keys)?;
    ahead.knows(who);
    let owners = found
        .iter()
        .map(|c| c.owner_uuid.clone())
        .filter(|o| !is_group(o));
    app.store.fetch_accounts(&mut ahead, owners.collect())?;
    let check = async {
        let (c, access) = pick(app, who, selector, found).await?;
        let owner = app.store.account(&c.owner_uuid)?;
        Ok(Checked {
            approved: scope(app, &c, who, access)?,
            enabled: match tool {
                Some(tool) => tool_enabled(app, &c, &who.uuid, tool)?,
                None => true,
            },
            connected: is_connected(app, &c, &who.uuid)?,
            owner_active: owner.is_none_or(|owner| owner.active()),
            connection: c,
        })
    };
    ahead.during(check).await
}
/// Find a usable connection by exact id, then by name: the caller's own first,
/// then the ones it looks after or was given. Ambiguity answers 409 with the ids.
pub async fn resolve(
    app: &App,
    who: &AccountRow,
    selector: &str,
    manage: bool,
) -> Result<(ConnectionRecord, Access)> {
    let found = app
        .store
        .called::<ConnectionRecord>("connection", selector)?;
    let mut ahead = Ahead::default();
    access_ahead(app, &mut ahead, who, &found)?;
    let (c, access) = ahead.during(pick(app, who, selector, found)).await?;
    if manage && !access.manages() {
        return Err(Error::new(
            403,
            "access_denied",
            "Only the owner and managers of this connection can change it.",
            "Ask one of them to make this change.",
        ));
    }
    Ok((c, access))
}
async fn pick(
    app: &App,
    who: &AccountRow,
    selector: &str,
    found: Vec<ConnectionRecord>,
) -> Result<(ConnectionRecord, Access)> {
    let mut candidates = Vec::new();
    for c in found {
        if let Some(access) = access(app, &c, who).await? {
            if c.id == selector {
                return Ok((c, access));
            }
            candidates.push((c, access));
        }
    }
    let mut own = candidates.iter().filter(|(_, a)| *a == Access::Owner);
    if own.next().is_some() && own.next().is_none() {
        candidates.retain(|(_, a)| *a == Access::Owner);
    }
    if candidates.len() > 1 {
        let listed = candidates
            .iter()
            .map(|(c, _)| {
                format!(
                    "{} (owner {})",
                    c.id,
                    accounts::reference(app, &c.owner_uuid).id
                )
            })
            .collect::<Vec<_>>()
            .join(", ");
        return Err(Error::new(
            409,
            "ambiguous_name",
            format!("More than one connection you can use is named `{selector}`: {listed}."),
            "Use the connection ID shown by connection ls.",
        ));
    }
    candidates.pop().ok_or_else(Error::missing)
}

/// Whether the provider account that runs `who`'s calls on `c` is there.
fn is_connected(app: &App, c: &ConnectionRecord, who: &str) -> Result<bool> {
    if c.auth_mode == "none" {
        return Ok(true);
    }
    let owner = execution_account(c, who);
    let Some(host) = &c.host_id else {
        let key = credential_key(&c.id, owner);
        return Ok(app
            .store
            .get::<ProviderGrant>("credential", &key)?
            .is_some());
    };
    let host = app.store.get::<crate::hosts::HostRecord>("host", host)?;
    let capability = host.and_then(|h| h.capabilities.get(&c.id).cloned());
    let said = |name| capability.as_ref().and_then(|v| v.get(name));
    Ok(if c.auth_mode == "shared" {
        said("shared_account_disconnected") != Some(&Value::Bool(true))
    } else {
        said("account_owners")
            .and_then(Value::as_array)
            .is_some_and(|owners| owners.iter().any(|v| v.as_str() == Some(owner)))
    })
}
/// The provider account status `account` has on `c`.
pub fn account_status(
    app: &App,
    c: &ConnectionRecord,
    account: &AccountRow,
) -> Result<AccountStatus> {
    if c.auth_mode == "none" {
        return Ok(AccountStatus {
            connected: true,
            account: None,
            connected_by: None,
            label: "No authentication".into(),
            kind: "none".into(),
            own_app: false,
            sign_in_again: false,
        });
    }
    let owner = execution_account(c, &account.uuid).to_owned();
    let reference = Some(accounts::reference(app, &owner));
    if c.host_id.is_some() {
        return Ok(AccountStatus {
            connected: is_connected(app, c, &account.uuid)?,
            account: reference,
            connected_by: None,
            label: if c.auth_mode == "shared" {
                "Host application account"
            } else {
                "Personal host account"
            }
            .into(),
            kind: "host".into(),
            own_app: false,
            sign_in_again: false,
        });
    }
    let key = credential_key(&c.id, &owner);
    let own_app = app.store.get::<Value>("own_app", &key)?.is_some();
    let grant = app.store.get::<ProviderGrant>("credential", &key)?;
    Ok(match grant {
        Some(g) => AccountStatus {
            connected: true,
            account: reference,
            sign_in_again: crate::oauth::stopped_working(&g).is_some() || g.maker_left(app)?,
            connected_by: g
                .connected_by
                .as_deref()
                .map(|uuid| accounts::reference(app, uuid)),
            label: g.label,
            kind: g.kind,
            own_app,
        },
        None => AccountStatus {
            connected: false,
            account: reference,
            connected_by: None,
            label: "Not connected".into(),
            kind: c.auth_mode.clone(),
            own_app,
            sign_in_again: false,
        },
    })
}
/// The owner as `who` sees it: an organization or team by its current name.
pub fn owner_view(app: &App, c: &ConnectionRecord, who: &AccountRow) -> AccountRef {
    let name = who
        .organization
        .as_ref()
        .and_then(|ctx| ctx.target(&c.owner_uuid))
        .map(|t| t.name.as_str())
        .unwrap_or_default();
    subject(app, &c.owner_uuid, name)
}
pub fn view(
    app: &App,
    c: ConnectionRecord,
    access: Access,
    who: &AccountRow,
) -> Result<Connection> {
    let account = account_status(app, &c, who)?;
    let scope = scope(app, &c, who, access)?.map(|tools| tools.into_iter().collect());
    let status = if let Some(host) = &c.host_id {
        match app.store.get::<crate::hosts::HostRecord>("host", host)? {
            Some(h) if h.last_seen > now() - 35 && h.registered.contains(&c.id) => {
                if !account.connected {
                    "authentication_required"
                } else {
                    let key = if c.auth_mode == "per-user" {
                        who.uuid.as_str()
                    } else {
                        ""
                    };
                    let health = h.capabilities.get(&c.id).and_then(|v| v.get("health"));
                    local_mcp_status(health.and_then(|v| v.get(key)), h.last_seen, now())
                }
            }
            _ => "offline",
        }
    } else if !account.connected || account.sign_in_again {
        "authentication_required"
    } else {
        "ready"
    };
    let manages = access.manages();
    let offer = crate::services::of(app, &c)?;
    let permissions = match &offer {
        Some(offer) => crate::services::permissions(app, &c, offer)?,
        None => vec![],
    };
    let (service, service_name) = offer.map(|o| (o.def.slug, o.def.name)).unzip();
    Ok(Connection {
        owner: owner_view(app, &c, who),
        status: status.into(),
        can_manage: manages,
        access: access.as_str().into(),
        account: Some(account),
        url: if manages { c.url } else { None },
        command: if manages { c.command } else { None },
        args: if manages { c.args } else { vec![] },
        id: c.id,
        name: c.name,
        description: c.description,
        transport: c.transport,
        host_id: c.host_id,
        auth_mode: c.auth_mode,
        visibility: c.visibility,
        allowed_tools: scope,
        service,
        service_name,
        permissions,
        created_at: c.created_at,
        updated_at: c.updated_at,
        version: c.version,
    })
}
pub(crate) fn local_mcp_status(health: Option<&Value>, reported_at: i64, at: i64) -> &'static str {
    let age = health
        .and_then(|v| v.get("age_seconds"))
        .and_then(Value::as_u64);
    if !age.is_some_and(|age| age.saturating_add(at.saturating_sub(reported_at).max(0) as u64) < 90)
    {
        return "checking";
    }
    match health
        .and_then(|v| v.get("online"))
        .and_then(Value::as_bool)
    {
        Some(true) => "ready",
        Some(false) => "offline",
        None => "checking",
    }
}

fn validate_name(name: &str) -> Result<()> {
    if name.is_empty()
        || name.len() > 80
        || !name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"_-".contains(&b))
    {
        return Err(Error::bad(
            "Names must contain 1–80 letters, digits, hyphens or underscores.",
        ));
    }
    Ok(())
}
/// The whole group, or `invited` for only the grants on the connection.
fn group_visibility<'a>(owner: &'a str, requested: &str) -> Result<&'a str> {
    match requested {
        "" | "invited" => Ok("invited"),
        v if v == owner => Ok(owner),
        _ => Err(Error::bad(
            "Choose invited, or the organization or team that owns the connection.",
        )),
    }
}
/// `invited` (default) or `circle`.
fn visibility(requested: &str) -> Result<&'static str> {
    match requested {
        "" | "invited" => Ok("invited"),
        "circle" => Ok("circle"),
        _ => Err(Error::bad("Choose invited or circle visibility.")),
    }
}
type Usable = Vec<(ConnectionRecord, Access)>;
/// Which part of a list, newest first. Without a `limit` it is all of it.
#[derive(Deserialize)]
pub struct Page {
    limit: Option<usize>,
    /// `next_cursor` of the page before.
    cursor: Option<String>,
}
impl Page {
    /// The connections on this page, and the cursor of the next one.
    fn of(&self, mut all: Usable) -> Result<(Usable, Option<String>)> {
        let Some(limit) = self.limit else {
            return Ok((all, None));
        };
        let place = |c: &ConnectionRecord| (Reverse(c.created_at), c.id.clone());
        all.sort_by_cached_key(|(c, _)| place(c));
        if let Some(cursor) = &self.cursor {
            let after = cursor
                .split_once('.')
                .and_then(|(at, id)| Some((Reverse(at.parse::<i64>().ok()?), id.to_owned())))
                .ok_or_else(|| Error::bad("This cursor is not from an earlier page."))?;
            all.retain(|(c, _)| place(c) > after);
        }
        let more = all.len() > limit.clamp(1, 200);
        all.truncate(limit.clamp(1, 200));
        let last = all.last().filter(|_| more);
        let next = last.map(|(c, _)| format!("{}.{}", c.created_at, c.id));
        Ok((all, next))
    }
}
pub async fn list(
    State(app): State<App>,
    a: Auth,
    Query(page): Query<Page>,
) -> Result<Json<Value>> {
    let all = app
        .store
        .list::<ConnectionRecord>("connection", Some(ENV))?;
    let mut ahead = Ahead::default();
    access_ahead(&app, &mut ahead, &a.account, &all)?;
    let usable = ahead
        .during(async {
            let mut usable = Vec::new();
            for c in all {
                if let Some(access) = access(&app, &c, &a.account).await? {
                    usable.push((c, access));
                }
            }
            Ok::<_, Error>(usable)
        })
        .await?;
    let (usable, next) = page.of(usable)?;
    let mut answer = json!({"data":views(&app, usable, &a.account)?});
    if let Some(next) = next {
        answer["next_cursor"] = json!(next);
    }
    Ok(Json(answer))
}
/// `view` for many, with a few statements for all of them together.
fn views(
    app: &App,
    usable: Vec<(ConnectionRecord, Access)>,
    who: &AccountRow,
) -> Result<Vec<Connection>> {
    let mut ahead = Ahead::default();
    let mut keys = Vec::new();
    let mut accounts = Vec::new();
    for (c, access) in &usable {
        keys.extend(status_keys(c, &who.uuid));
        keys.extend(c.host_id.is_none().then(|| ("tools", c.id.clone())));
        keys.extend(c.host_id.iter().map(|host| ("host", host.clone())));
        if *access == Access::Invited {
            let grants = subjects(c, who)
                .into_iter()
                .map(|s| ("grant", grant_key(&c.id, s)));
            keys.extend(grants);
        }
        accounts.push(c.owner_uuid.clone());
    }
    app.store.fetch(&mut ahead, keys)?;
    app.store.fetch_all(&mut ahead, "service")?;
    accounts.retain(|uuid| !is_group(uuid));
    ahead.knows(who);
    let (connections, _): (Vec<_>, Vec<_>) = usable.iter().cloned().unzip();
    let mut ahead = status_accounts(app, ahead, &who.uuid, &connections)?;
    app.store.fetch_accounts(&mut ahead, accounts)?;
    ahead.while_in(|| {
        (usable.into_iter())
            .map(|(c, access)| view(app, c, access, who))
            .collect()
    })
}
pub async fn get(State(app): State<App>, a: Auth, Path(name): Path<String>) -> Result<Json<Value>> {
    let found = resolve(&app, &a.account, &name, false).await?;
    let data = views(&app, vec![found], &a.account)?.pop();
    Ok(Json(json!({"data":data})))
}
pub async fn create(
    State(app): State<App>,
    a: Auth,
    Json(input): Json<ConnectionInput>,
) -> Result<Json<Value>> {
    let (c, access) = make(&app, &a, input, None).await?;
    let data = view(&app, c, access, &a.account)?;
    crate::ting::ensure(&app, a);
    Ok(Json(json!({"data":data})))
}
pub async fn make(
    app: &App,
    a: &Auth,
    input: ConnectionInput,
    service: Option<String>,
) -> Result<(ConnectionRecord, Access)> {
    validate_name(&input.name)?;
    let group_owner = input
        .owner
        .as_deref()
        .or(Some(input.visibility.as_str()).filter(|v| is_group(v)));
    let visibility = if let Some(owner) = group_owner {
        if a.account
            .organization
            .as_ref()
            .and_then(|ctx| ctx.access(owner))
            != Some(Access::GroupManager)
        {
            return Err(Error::new(
                403,
                "access_denied",
                "Only an admin of the organization or team can add a connection for it.",
                "Ask an admin, or create the connection for yourself.",
            ));
        }
        group_visibility(owner, &input.visibility)?
    } else {
        visibility(&input.visibility)?
    };
    if !matches!(input.transport.as_str(), "http" | "stdio")
        || !matches!(input.auth_mode.as_str(), "none" | "per-user" | "shared")
    {
        return Err(Error::bad(
            "Choose a supported transport, authentication mode and visibility.",
        ));
    }
    if input.description.len() > 4096
        || input.args.len() > 128
        || input.args.iter().any(|x| x.len() > 8192)
    {
        return Err(Error::bad("Connection configuration is too large."));
    }
    let host = if let Some(host) = &input.host_id {
        Some(crate::hosts::owned(app, &a.account, host).await?.host.id)
    } else {
        None
    };
    if input.transport == "stdio" {
        if host.is_none()
            || input
                .command
                .as_ref()
                .is_none_or(|p| !std::path::Path::new(p).is_absolute())
        {
            return Err(Error::bad(
                "stdio requires a registered host you own and an absolute executable path.",
            ));
        }
    } else {
        let u = input
            .url
            .as_ref()
            .ok_or_else(|| Error::bad("HTTP connections require a URL."))?;
        let parsed = url::Url::parse(u).map_err(|_| Error::bad("The MCP URL is invalid."))?;
        if !matches!(parsed.scheme(), "http" | "https")
            || !parsed.username().is_empty()
            || parsed.password().is_some()
            || parsed.fragment().is_some()
        {
            return Err(Error::bad(
                "Use an HTTP(S) MCP URL without embedded credentials or fragments.",
            ));
        }
        if host.is_none() {
            crate::execution::check_address(app, u).await?;
        }
    }
    let owner = group_owner.unwrap_or(a.uuid()).to_owned();
    let mut c = ConnectionRecord {
        id: String::new(),
        name: input.name,
        description: input.description,
        owner_uuid: owner.clone(),
        transport: input.transport,
        url: input.url,
        host_id: host,
        command: input.command,
        args: input.args,
        auth_mode: input.auth_mode,
        visibility: visibility.into(),
        created_by: a.uuid().into(),
        service,
        created_at: now(),
        updated_at: now(),
        version: 1,
        other: Map::new(),
    };
    let name = c.name.clone();
    let (c, _) =
        app.store
            .create_public("connection", ENV, &owner, &owner, Some(&name), None, |id| {
                c.id = id;
                c
            })?;
    let access = if is_group(&c.owner_uuid) {
        Access::GroupManager
    } else {
        Access::Owner
    };
    Ok((c, access))
}
pub async fn update(
    State(app): State<App>,
    Live(a): Live,
    Path(name): Path<String>,
    Json(input): Json<ConnectionUpdate>,
) -> Result<Json<Value>> {
    let (mut c, access) = resolve(&app, &a.account, &name, true).await?;
    let previous = c.version;
    if input.version.is_some_and(|v| v != previous) {
        return Err(Error::new(
            409,
            "revision_conflict",
            "This connection changed.",
            "Refresh before applying the change.",
        ));
    }
    let mut narrowed = false;
    if let Some(name) = input.name {
        validate_name(&name)?;
        c.name = name
    }
    if let Some(d) = input.description {
        if d.len() > 4096 {
            return Err(Error::bad("Description is too long."));
        }
        c.description = d
    }
    if let Some(v) = input.visibility
        && v != c.visibility
    {
        c.visibility = if is_group(&c.owner_uuid) {
            group_visibility(&c.owner_uuid, &v)?.into()
        } else {
            visibility(&v)?.into()
        };
        narrowed = true;
    }
    c.updated_at = now();
    c.version += 1;
    // The record's storage revision equals the connection version read above, so
    // a concurrent edit makes this write fail with revision_conflict.
    c.save(&app, Some(previous))?;
    if narrowed {
        crate::execution::invalidate_connection(&app, &c.id)?;
    }
    Ok(Json(json!({"data":view(&app, c, access, &a.account)?})))
}
pub async fn remove(
    State(app): State<App>,
    Live(a): Live,
    Path(name): Path<String>,
) -> Result<Json<Value>> {
    let (c, access) = resolve(&app, &a.account, &name, true).await?;
    if !access.owns() {
        return Err(owners_only("delete this connection"));
    }
    app.store.delete_connection(&c.id)?;
    crate::execution::invalidate_connection(&app, &c.id)?;
    crate::execution::forget_calls(&app, &c.id)?;
    Ok(Json(json!({"data":{"deleted":true}})))
}

fn owners_only(action: &str) -> Error {
    Error::new(
        403,
        "owner_only",
        format!("Only the owner can {action}."),
        "Ask the connection's owner. For an organization's connection, that is any of its admins.",
    )
}
/// How the API shows whoever a grant or an owner field names.
pub fn subject(app: &App, key: &str, group_name: &str) -> AccountRef {
    if !is_group(key) {
        return accounts::reference(app, key);
    }
    AccountRef {
        uuid: key.into(),
        id: key.into(),
        kind: key.split(':').next().unwrap_or_default().into(),
        display_name: if group_name.is_empty() {
            org_of(key).into()
        } else {
            group_name.into()
        },
        pfp_url: None,
    }
}
fn grant_view(app: &App, g: &GrantRecord) -> AccessGrant {
    AccessGrant {
        account: subject(app, &g.account_uuid, &g.group_name),
        role: if g.role == "manage" { "manage" } else { "use" }.into(),
        tools: g.tools.clone(),
        created_at: g.created_at,
        created_by: g
            .created_by
            .as_deref()
            .map(|uuid| accounts::reference(app, uuid)),
    }
}
pub async fn access_list(
    State(app): State<App>,
    a: Auth,
    Path(name): Path<String>,
) -> Result<Json<Value>> {
    let (c, _) = resolve(&app, &a.account, &name, true).await?;
    let values = app
        .store
        .list::<GrantRecord>("grant", None)?
        .into_iter()
        .filter(|g| g.connection_id == c.id && !g.account_uuid.is_empty())
        .map(|g| grant_view(&app, &g))
        .collect::<Vec<_>>();
    Ok(Json(json!({"data":values})))
}
/// Everyone with permission on anything the caller manages, in one answer.
pub async fn access_overview(State(app): State<App>, a: Auth) -> Result<Json<Value>> {
    let mut grants: BTreeMap<String, Vec<AccessGrant>> = BTreeMap::new();
    for g in app.store.list::<GrantRecord>("grant", None)? {
        grants
            .entry(g.connection_id.clone())
            .or_default()
            .push(grant_view(&app, &g));
    }
    let mut out = Vec::new();
    for c in app
        .store
        .list::<ConnectionRecord>("connection", Some(ENV))?
    {
        if access(&app, &c, &a.account)
            .await?
            .is_some_and(Access::manages)
        {
            out.push(ConnectionAccess {
                owner: owner_view(&app, &c, &a.account),
                grants: grants.remove(&c.id).unwrap_or_default(),
                connection_id: c.id,
                connection_name: c.name,
                visibility: c.visibility,
            });
        }
    }
    Ok(Json(json!({"data":out})))
}
/// Tools a manager last saw on `c` (see `remember_tools`).
pub fn known_tools(app: &App, connection: &str) -> Result<Vec<ToolSummary>> {
    Ok(app
        .store
        .get::<ToolsRecord>("tools", connection)?
        .map(|r| r.tools)
        .unwrap_or_default())
}
#[derive(Serialize, Deserialize)]
struct ToolsRecord {
    connection_id: String,
    tools: Vec<ToolSummary>,
}
/// Keep what `tools/list` returned, so permission can be asked for and given by
/// tool name without running the connection as somebody who has no access.
pub fn remember_tools(
    app: &App,
    c: &ConnectionRecord,
    result: &Value,
    first_page: bool,
) -> Result<()> {
    let Some(listed) = result.get("tools").and_then(Value::as_array) else {
        return Ok(());
    };
    // shortcut: a list of several pages keeps tools the provider removed, until it fits one page again.
    let mut tools = if first_page && result.get("nextCursor").is_none_or(Value::is_null) {
        Vec::new()
    } else {
        known_tools(app, &c.id)?
    };
    for tool in listed {
        let Some(name) = tool.get("name").and_then(Value::as_str) else {
            continue;
        };
        tools.retain(|t| t.name != name);
        tools.push(ToolSummary {
            name: name.into(),
            description: tool
                .get("description")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .chars()
                .take(300)
                .collect(),
            read_only: tool
                .pointer("/annotations/readOnlyHint")
                .and_then(Value::as_bool),
        });
    }
    tools.truncate(1000);
    let record = ToolsRecord {
        connection_id: c.id.clone(),
        tools,
    };
    app.store
        .put("tools", &c.id, ENV, "", "", None, &record, None)
}
/// Validated, deduplicated tool names.
pub fn tool_names(names: Vec<String>, max: usize) -> Result<Vec<String>> {
    let names: BTreeSet<String> = names.iter().map(|n| n.trim().to_owned()).collect();
    if names.is_empty() || names.len() > max {
        return Err(Error::bad(format!("Name 1 to {max} tools.")));
    }
    if names
        .iter()
        .any(|n| n.is_empty() || n.len() > 256 || n.chars().any(char::is_control))
    {
        return Err(Error::bad("A tool name must contain 1–256 characters."));
    }
    Ok(names.into_iter().collect())
}
/// Silicons are not open to the world: sharing with a Silicon outside the
/// sharer's circle needs the Silicon (or its custodian) to have allowed the sharer.
pub async fn ensure_reachable(app: &App, from: &AccountRow, to: &AccountRow) -> Result<()> {
    if !to.is_silicon()
        || accounts::same_circle(app, from, to).await
        || app.store.allows(&to.uuid, &from.uuid)?
    {
        return Ok(());
    }
    Err(Error::new(
        403,
        "silicon_not_reachable",
        format!(
            "{} accepts shares only from its custodian, the custodian's other Silicons and accounts it has allowed.",
            to.label()
        ),
        &format!(
            "Ask {} or its custodian to allow {} (silicon-connect allow add {}), then share again.",
            to.label(),
            from.label(),
            from.label()
        ),
    ))
}
pub async fn invite(
    State(app): State<App>,
    Live(a): Live,
    Path(name): Path<String>,
    Json(input): Json<AccessInput>,
) -> Result<Json<Value>> {
    let (c, access) = resolve(&app, &a.account, &name, true).await?;
    let manage = match input.role.as_deref().unwrap_or("use") {
        "use" => false,
        "manage" => true,
        _ => return Err(Error::bad("Choose the role use or manage.")),
    };
    if manage && !access.owns() {
        return Err(owners_only("make somebody a manager"));
    }
    let tools = input.tools.map(|t| tool_names(t, 200)).transpose()?;
    crate::services::check_names(&app, &c, tools.as_deref().unwrap_or_default())?;
    if manage && tools.is_some() {
        return Err(Error::bad(
            "A manager can use every tool. Leave out tools, or choose the role use.",
        ));
    }
    let org = is_group(&c.owner_uuid).then(|| org_of(&c.owner_uuid));
    let (key, group_name) = if is_group(&input.account) {
        let target = a
            .account
            .organization
            .as_ref()
            .and_then(|ctx| ctx.target(&input.account))
            .filter(|t| Some(t.org_id.as_str()) == org)
            .ok_or_else(|| {
                Error::bad(if org.is_none() {
                    "Teams can only be added to a connection that belongs to their organization. Create the connection for the organization first."
                } else {
                    "Choose a team of the organization this connection belongs to."
                })
            })?;
        (input.account.clone(), target.name.clone())
    } else {
        let target = accounts::resolve(&app, a.uuid(), &input.account).await?;
        if let Some(org) = org {
            let detail = crate::organizations::detail(&app, &a, org).await?;
            if !detail.members.iter().any(|m| m.account.uuid == target.uuid) {
                return Err(Error::bad(format!(
                    "{} is not a member of this organization that you can see. Only members can use its connections.",
                    target.label()
                )));
            }
        } else {
            if target.uuid == c.owner_uuid {
                return Err(Error::bad(
                    "The owner already has access to its own connection.",
                ));
            }
            ensure_reachable(&app, &a.account, &target).await?;
        }
        (target.uuid, String::new())
    };
    let proposed = GrantRecord {
        connection_id: c.id.clone(),
        account_uuid: key.clone(),
        group_name,
        role: if manage { "manage" } else { "use" }.into(),
        tools,
        created_at: now(),
        created_by: Some(a.uuid().into()),
        other: Map::new(),
    };
    let _guard = app.lock(&format!("connection:{}", c.id)).await?;
    let existing = app
        .store
        .get::<GrantRecord>("grant", &grant_key(&c.id, &key))?;
    if existing.as_ref().is_some_and(|g| g.role == "manage") && !access.owns() {
        return Err(owners_only("change a manager"));
    }
    let grant = give(&app, &c, a.uuid(), proposed, existing, true)?;
    // Giving access yourself ends an earlier "don't ask again".
    app.store.delete(
        "ask_block",
        &crate::requests::block_key(&c.owner_uuid, &grant.account_uuid),
    )?;
    Ok(Json(json!({"data":grant_view(&app, &grant)})))
}
/// Store a grant, replacing the role and tools of an existing one. The caller holds
/// the connection's lock. A new account hears about it when `announce` is set.
pub fn give(
    app: &App,
    c: &ConnectionRecord,
    sender: &str,
    proposed: GrantRecord,
    existing: Option<GrantRecord>,
    announce: bool,
) -> Result<GrantRecord> {
    let key = grant_key(&c.id, &proposed.account_uuid);
    if let Some(existing) = existing {
        let changed = app
            .store
            .update::<GrantRecord>("grant", &key, |g| {
                g.role.clone_from(&proposed.role);
                g.tools.clone_from(&proposed.tools);
                true
            })?
            .ok_or_else(Error::missing)?;
        let keeps = match (&existing.tools, &changed.tools) {
            (_, None) => true,
            (None, Some(_)) => false,
            (Some(before), Some(after)) => before.iter().all(|t| after.contains(t)),
        };
        if !keeps || existing.role == "manage" && changed.role != "manage" {
            crate::execution::invalidate_connection(app, &c.id)?;
        }
        return Ok(changed);
    }
    if !announce || is_group(&proposed.account_uuid) {
        app.store.put(
            "grant",
            &key,
            ENV,
            &c.owner_uuid,
            &c.owner_uuid,
            None,
            &proposed,
            None,
        )?;
        return Ok(proposed);
    }
    crate::ting::grant(
        app,
        &key,
        crate::ting::ShareDetails {
            kind: crate::ting::Share::Connection,
            owner: &c.owner_uuid,
            recipient: &proposed.account_uuid,
            sender,
            resource_id: &c.id,
            name: &c.name,
        },
        &proposed,
    )
}
/// The uuid a path segment names: a uuid with a grant, a cached current id, or
/// (for anything else) a lookup in Accounts.
async fn named_account(app: &App, caller: &str, connection: &str, input: &str) -> Result<String> {
    if app
        .store
        .get::<GrantRecord>("grant", &grant_key(connection, input))?
        .is_some()
    {
        return Ok(input.into());
    }
    Ok(accounts::resolve(app, caller, input).await?.uuid)
}
pub async fn uninvite(
    State(app): State<App>,
    Live(a): Live,
    Path((name, account)): Path<(String, String)>,
) -> Result<Json<Value>> {
    let (c, access) = resolve(&app, &a.account, &name, true).await?;
    let uuid = named_account(&app, a.uuid(), &c.id, &account).await?;
    if !access.owns()
        && uuid != a.uuid()
        && app
            .store
            .get::<GrantRecord>("grant", &grant_key(&c.id, &uuid))?
            .is_some_and(|g| g.role == "manage")
    {
        return Err(owners_only("remove a manager"));
    }
    app.store.delete("grant", &grant_key(&c.id, &uuid))?;
    crate::execution::invalidate_connection(&app, &c.id)?;
    Ok(Json(json!({"data":{"deleted":true}})))
}
fn policy_view(app: &App, p: PolicyRecord) -> ToolPolicy {
    ToolPolicy {
        account: p
            .account_uuid
            .as_deref()
            .map(|uuid| accounts::reference(app, uuid)),
        tool: p.tool,
        enabled: p.enabled,
    }
}
pub async fn policies(
    State(app): State<App>,
    a: Auth,
    Path(name): Path<String>,
) -> Result<Json<Value>> {
    let (c, access) = resolve(&app, &a.account, &name, false).await?;
    let out = app
        .store
        .list::<PolicyRecord>("policy", None)?
        .into_iter()
        .filter(|p| {
            p.connection_id == c.id
                && !p.tool.is_empty()
                && (access.manages()
                    || p.account_uuid.is_none()
                    || p.account_uuid.as_deref() == Some(a.uuid()))
        })
        .map(|p| policy_view(&app, p))
        .collect::<Vec<_>>();
    Ok(Json(json!({"data":out})))
}
pub async fn set_policy(
    State(app): State<App>,
    Live(a): Live,
    Path(name): Path<String>,
    Json(p): Json<ToolPolicyInput>,
) -> Result<Json<Value>> {
    let (c, _) = resolve(&app, &a.account, &name, true).await?;
    if p.tool.is_empty() || p.tool.len() > 256 {
        return Err(Error::bad("A tool name is required."));
    }
    let account = match p.account.as_deref().filter(|s| !s.is_empty()) {
        Some(input) => Some(accounts::resolve(&app, a.uuid(), input).await?.uuid),
        None => None,
    };
    let record = PolicyRecord {
        connection_id: c.id.clone(),
        tool: p.tool,
        account_uuid: account,
        enabled: p.enabled,
        other: Map::new(),
    };
    app.store.put(
        "policy",
        &policy_key(&c.id, &record.tool, record.account_uuid.as_deref()),
        ENV,
        &c.owner_uuid,
        &c.owner_uuid,
        None,
        &record,
        None,
    )?;
    if !record.enabled {
        crate::execution::invalidate_connection(&app, &c.id)?;
    }
    Ok(Json(json!({"data":policy_view(&app, record)})))
}

#[derive(Deserialize, Default)]
pub struct AccountQuery {
    /// Whose personal provider account to inspect or disconnect: a Silicon the
    /// caller looks after (`c:`/`si:` id or uuid). Default: the caller.
    pub account: Option<String>,
}
/// The account a provider-account request is about: the caller, or a Silicon the
/// caller looks after (custodians may inspect and disconnect, never connect).
async fn account_subject(app: &App, a: &Auth, query: &AccountQuery) -> Result<AccountRow> {
    let Some(input) = query.account.as_deref().filter(|s| !s.is_empty()) else {
        return Ok(a.account.clone());
    };
    let target = accounts::resolve(app, a.uuid(), input).await?;
    if target.uuid == a.uuid() {
        return Ok(a.account.clone());
    }
    if !accounts::looks_after(app, &a.account, &target).await {
        return Err(Error::new(
            403,
            "access_denied",
            "You can only manage the provider accounts of Silicons you look after.",
            "Leave out account to manage your own provider account.",
        ));
    }
    Ok(target)
}
pub async fn account_get(
    State(app): State<App>,
    Live(a): Live,
    Path(name): Path<String>,
    Query(query): Query<AccountQuery>,
) -> Result<Json<Value>> {
    let (c, _) = resolve(&app, &a.account, &name, false).await?;
    let subject = account_subject(&app, &a, &query).await?;
    Ok(Json(json!({"data":account_status(&app, &c, &subject)?})))
}
#[derive(Deserialize)]
pub struct AccountInput {
    pub kind: String,
    pub secret: String,
    pub label: Option<String>,
    pub header_name: Option<String>,
}
pub async fn account_set(
    State(app): State<App>,
    Live(a): Live,
    Path(name): Path<String>,
    Json(input): Json<AccountInput>,
) -> Result<Json<Value>> {
    let (c, access) = resolve(&app, &a.account, &name, false).await?;
    if c.host_id.is_some() {
        return Err(Error::new(
            400,
            "configure_on_host",
            "Local connection credentials belong on their execution host.",
            "Run account connect on the registered host.",
        ));
    }
    if c.auth_mode == "none" || c.auth_mode == "shared" && !access.manages() {
        return Err(Error::denied());
    }
    if !matches!(input.kind.as_str(), "bearer" | "header")
        || input.secret.is_empty()
        || input.secret.len() > 16384
        || input.secret.contains(['\r', '\n'])
    {
        return Err(Error::bad("Provide a valid protected provider credential."));
    }
    crate::execution::network_policy(&app, c.url.as_deref().ok_or_else(Error::internal)?).await?;
    let h = input.header_name.as_deref().unwrap_or("Authorization");
    if input.kind == "header"
        && (!h.to_ascii_lowercase().starts_with("x-")
            || h.len() > 100
            || h.contains(['\r', '\n'])
            || axum::http::HeaderName::from_bytes(h.as_bytes()).is_err())
    {
        return Err(Error::bad(
            "Custom credential headers must be an X- header.",
        ));
    }
    let owner = execution_account(&c, a.uuid()).to_owned();
    let key = credential_key(&c.id, &owner);
    let _guard = app.lock(&format!("credential:{key}")).await?;
    let (c, _) = resolve(&app, &a.account, &c.id, c.auth_mode == "shared").await?;
    crate::oauth::bump_epoch(&app, &c, &owner)?;
    let g = ProviderGrant {
        connection_id: c.id.clone(),
        owner_uuid: owner.clone(),
        connected_by: Some(a.uuid().into()),
        label: input.label.unwrap_or_else(|| a.account.label().to_owned()),
        kind: input.kind,
        secret: input.secret,
        header_name: input.header_name,
        oauth: None,
        other: Map::new(),
    };
    app.store.put(
        "credential",
        &key,
        ENV,
        &c.owner_uuid,
        &owner,
        None,
        &g,
        None,
    )?;
    crate::execution::invalidate_connection(&app, &c.id)?;
    Ok(Json(json!({"data":account_status(&app, &c, &a.account)?})))
}
pub async fn account_remove(
    State(app): State<App>,
    Live(a): Live,
    Path(name): Path<String>,
    Query(query): Query<AccountQuery>,
) -> Result<Json<Value>> {
    // Whoever signed the connection's account in can take it back, whatever became of
    // their access to the connection.
    let made = |c: &ConnectionRecord| {
        app.store
            .get::<ProviderGrant>("credential", &credential_key(&c.id, &c.owner_uuid))
            .map(|g| c.auth_mode == "shared" && g.is_some_and(|g| g.made_by(a.uuid())))
    };
    let own = match app.store.get::<ConnectionRecord>("connection", &name)? {
        Some(c) if made(&c)? => Some(c),
        _ => None,
    };
    let (c, own) = match own {
        Some(c) => (c, true),
        None => {
            let (c, access) = resolve(&app, &a.account, &name, false).await?;
            let own = made(&c)?;
            if c.auth_mode == "shared" && !access.manages() && !own {
                return Err(Error::denied());
            }
            (c, own)
        }
    };
    if c.host_id.is_some() {
        return Err(Error::new(
            400,
            "configure_on_host",
            "Local credentials must be disconnected on their execution host.",
            "Run account disconnect on the registered host.",
        ));
    }
    let subject = account_subject(&app, &a, &query).await?;
    let owner = execution_account(&c, &subject.uuid).to_owned();
    let key = credential_key(&c.id, &owner);
    let _guard = app.lock(&format!("credential:{key}")).await?;
    if !own || !made(&c)? {
        let (_, access) = resolve(&app, &a.account, &c.id, false).await?;
        if c.auth_mode == "shared" && !access.manages() {
            return Err(Error::denied());
        }
    }
    disconnect(&app, &c, &owner)?;
    Ok(Json(json!({"data":{"disconnected":true}})))
}
/// Delete the provider account `owner` has on `c`, and what its calls sent and received.
fn disconnect(app: &App, c: &ConnectionRecord, owner: &str) -> Result<()> {
    drop_sign_in(app, c, owner)?;
    crate::execution::erase_content(app, |r| {
        r.invocation.connection_id == c.id && r.execution_account_uuid.as_deref() == Some(owner)
    })
}
fn drop_sign_in(app: &App, c: &ConnectionRecord, owner: &str) -> Result<()> {
    crate::oauth::bump_epoch(app, c, owner)?;
    app.store
        .delete("credential", &credential_key(&c.id, owner))?;
    crate::execution::invalidate_connection(app, &c.id)
}
/// Disconnect every provider account that `uuid` signed in, also for a team.
pub fn disconnect_made_by(app: &App, uuid: &str) -> Result<()> {
    for g in app.store.list::<ProviderGrant>("credential", None)? {
        if g.made_by(uuid)
            && let Some(c) = app.store.get("connection", &g.connection_id)?
        {
            disconnect(app, &c, &g.owner_uuid)?;
        }
    }
    Ok(())
}
/// Forget the sign-ins of organizations and teams from before their maker was recorded:
/// nobody could be asked about them, and they would outlive every account.
pub fn drop_unowned(app: &App) -> Result<()> {
    for g in app.store.list::<ProviderGrant>("credential", None)? {
        if is_group(&g.owner_uuid)
            && g.connected_by.is_none()
            && let Some(c) = app.store.get("connection", &g.connection_id)?
        {
            drop_sign_in(app, &c, &g.owner_uuid)?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod health_tests {
    use super::*;
    #[test]
    fn status_requires_a_recent_protocol_probe() {
        assert_eq!(local_mcp_status(None, 100, 100), "checking");
        assert_eq!(
            local_mcp_status(Some(&json!({"age_seconds":null,"online":false})), 100, 100),
            "checking"
        );
        assert_eq!(
            local_mcp_status(Some(&json!({"age_seconds":3,"online":true})), 100, 105),
            "ready"
        );
        assert_eq!(
            local_mcp_status(Some(&json!({"age_seconds":3,"online":false})), 100, 105),
            "offline"
        );
        assert_eq!(
            local_mcp_status(Some(&json!({"age_seconds":89,"online":true})), 100, 105),
            "checking"
        );
        assert_eq!(
            local_mcp_status(
                Some(&json!({"age_seconds":u64::MAX,"online":true})),
                100,
                105
            ),
            "checking"
        );
    }
}

#[cfg(test)]
mod access_tests {
    use super::*;
    use crate::test_support::{Fixture, connection, fixture};
    use axum::http::StatusCode;

    /// Ada looks after Scout and Pilot; Bob looks after Rover; Cy is on its own.
    async fn people() -> Fixture {
        let f = fixture().await;
        f.carbon("Ada", "c:ada");
        f.silicon("Scout", "si:scout", "Ada");
        f.silicon("Pilot", "si:pilot", "Ada");
        f.carbon("Bob", "c:bob");
        f.silicon("Rover", "si:rover", "Bob");
        f.carbon("Cy", "c:cy");
        f
    }
    async fn ids(f: &Fixture, who: &str) -> Vec<(String, String)> {
        let (status, body) = f.as_(who, "GET", "/api/v1/connections", None).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        let mut out: Vec<(String, String)> = body["data"]
            .as_array()
            .unwrap()
            .iter()
            .map(|c| {
                (
                    c["name"].as_str().unwrap().into(),
                    c["access"].as_str().unwrap().into(),
                )
            })
            .collect();
        out.sort();
        out
    }

    #[tokio::test]
    async fn owners_custodians_circles_and_invitations_decide_access() {
        let f = people().await;
        let (status, body) = f
            .as_(
                "Scout",
                "POST",
                "/api/v1/connections",
                Some(connection("scout-private", "none", "")),
            )
            .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        let scout_private = body["data"]["id"].as_str().unwrap().to_owned();
        assert_eq!(body["data"]["visibility"], "invited");
        assert_eq!(body["data"]["owner"]["id"], "si:scout");
        assert_eq!(body["data"]["access"], "owner");
        f.as_(
            "Scout",
            "POST",
            "/api/v1/connections",
            Some(connection("scout-circle", "none", "circle")),
        )
        .await;
        f.as_(
            "Ada",
            "POST",
            "/api/v1/connections",
            Some(connection("ada-circle", "none", "circle")),
        )
        .await;
        f.as_(
            "Bob",
            "POST",
            "/api/v1/connections",
            Some(connection("bob-circle", "none", "circle")),
        )
        .await;
        // Ada looks after Scout: she sees and manages everything Scout owns.
        assert_eq!(
            ids(&f, "Ada").await,
            vec![
                ("ada-circle".into(), "owner".into()),
                ("scout-circle".into(), "custodian".into()),
                ("scout-private".into(), "custodian".into()),
            ]
        );
        // Pilot shares Ada's circle: circle connections only, never private ones.
        assert_eq!(
            ids(&f, "Pilot").await,
            vec![
                ("ada-circle".into(), "circle".into()),
                ("scout-circle".into(), "circle".into()),
            ]
        );
        // Bob, Rover and Cy are outside it.
        assert_eq!(
            ids(&f, "Bob").await,
            vec![("bob-circle".into(), "owner".into())]
        );
        assert_eq!(
            ids(&f, "Rover").await,
            vec![("bob-circle".into(), "circle".into())]
        );
        assert!(ids(&f, "Cy").await.is_empty());
        let (status, body) = f
            .as_(
                "Cy",
                "GET",
                &format!("/api/v1/connections/{scout_private}"),
                None,
            )
            .await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
        // The custodian manages: rename, then share with a Carbon outside the circle.
        let (status, body) = f
            .as_(
                "Ada",
                "PATCH",
                &format!("/api/v1/connections/{scout_private}"),
                Some(json!({"name":"scout-tools","version":1})),
            )
            .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(body["data"]["can_manage"], true);
        let (status, body) = f
            .as_(
                "Ada",
                "POST",
                &format!("/api/v1/connections/{scout_private}/access"),
                Some(json!({"account":"c:cy"})),
            )
            .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(body["data"]["account"]["uuid"], "Cy");
        assert_eq!(body["data"]["account"]["id"], "c:cy");
        assert_eq!(body["data"]["created_by"]["id"], "c:ada");
        assert_eq!(
            ids(&f, "Cy").await,
            vec![("scout-tools".into(), "invited".into())]
        );
        // Use does not grant management.
        let (status, body) = f
            .as_(
                "Cy",
                "DELETE",
                &format!("/api/v1/connections/{scout_private}"),
                None,
            )
            .await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
        let (status, _) = f
            .as_(
                "Pilot",
                "PATCH",
                "/api/v1/connections/scout-circle",
                Some(json!({"name":"taken"})),
            )
            .await;
        assert_eq!(status, StatusCode::FORBIDDEN);
        // Revoking by the account's id removes access.
        let (status, _) = f
            .as_(
                "Scout",
                "DELETE",
                &format!("/api/v1/connections/{scout_private}/access/c:cy"),
                None,
            )
            .await;
        assert_eq!(status, StatusCode::OK);
        assert!(ids(&f, "Cy").await.is_empty());
    }

    #[tokio::test]
    async fn silicons_outside_the_circle_must_allow_a_sharer_first() {
        let f = people().await;
        let (_, body) = f
            .as_(
                "Cy",
                "POST",
                "/api/v1/connections",
                Some(connection("cy-tools", "none", "")),
            )
            .await;
        let id = body["data"]["id"].as_str().unwrap().to_owned();
        let share = |who: &'static str| json!({"account": who});
        let (status, body) = f
            .as_(
                "Cy",
                "POST",
                &format!("/api/v1/connections/{id}/access"),
                Some(share("si:rover")),
            )
            .await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
        assert_eq!(body["error"]["code"], "silicon_not_reachable");
        assert!(
            body["error"]["recovery"]
                .as_str()
                .unwrap()
                .contains("silicon-connect allow add c:cy")
        );
        // Carbons are reachable by anyone signed in.
        let (status, _) = f
            .as_(
                "Cy",
                "POST",
                &format!("/api/v1/connections/{id}/access"),
                Some(share("c:bob")),
            )
            .await;
        assert_eq!(status, StatusCode::OK);
        // Rover's custodian allows Cy; then the share goes through.
        let (status, body) = f
            .as_(
                "Bob",
                "POST",
                "/api/v1/allow",
                Some(json!({"account":"c:cy","silicon":"si:rover"})),
            )
            .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(body["data"]["silicon"]["id"], "si:rover");
        assert_eq!(body["data"]["account"]["id"], "c:cy");
        let (status, body) = f.as_("Rover", "GET", "/api/v1/allow", None).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(body["data"].as_array().unwrap().len(), 1);
        let (status, body) = f
            .as_(
                "Cy",
                "POST",
                &format!("/api/v1/connections/{id}/access"),
                Some(share("si:rover")),
            )
            .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        // Nobody else manages Rover's list; Carbons have none.
        let (status, _) = f
            .as_(
                "Ada",
                "POST",
                "/api/v1/allow",
                Some(json!({"account":"c:ada","silicon":"si:rover"})),
            )
            .await;
        assert_eq!(status, StatusCode::FORBIDDEN);
        let (status, body) = f.as_("Cy", "GET", "/api/v1/allow", None).await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        assert_eq!(body["error"]["code"], "not_a_silicon");
        // Within a circle no allowance is needed.
        let (_, body) = f
            .as_(
                "Ada",
                "POST",
                "/api/v1/connections",
                Some(connection("ada-tools", "none", "")),
            )
            .await;
        let ada = body["data"]["id"].as_str().unwrap().to_owned();
        let (status, _) = f
            .as_(
                "Ada",
                "POST",
                &format!("/api/v1/connections/{ada}/access"),
                Some(share("si:pilot")),
            )
            .await;
        assert_eq!(status, StatusCode::OK);
        // Removing the allowance blocks new shares (existing grants stay).
        let (status, _) = f.as_("Rover", "DELETE", "/api/v1/allow/c:cy", None).await;
        assert_eq!(status, StatusCode::OK);
        let (_, body) = f
            .as_(
                "Cy",
                "POST",
                "/api/v1/connections",
                Some(connection("cy-more", "none", "")),
            )
            .await;
        let more = body["data"]["id"].as_str().unwrap().to_owned();
        let (status, _) = f
            .as_(
                "Cy",
                "POST",
                &format!("/api/v1/connections/{more}/access"),
                Some(share("si:rover")),
            )
            .await;
        assert_eq!(status, StatusCode::FORBIDDEN);
    }

    #[tokio::test]
    async fn ids_resolve_through_accounts() {
        let f = people().await;
        let (_, body) = f
            .as_(
                "Ada",
                "POST",
                "/api/v1/connections",
                Some(connection("docs", "none", "")),
            )
            .await;
        assert_eq!(body["data"]["visibility"], "invited");
        let id = body["data"]["id"].as_str().unwrap().to_owned();
        let (status, body) = f
            .as_(
                "Ada",
                "POST",
                &format!("/api/v1/connections/{id}/access"),
                Some(json!({"account":"c:nobody"})),
            )
            .await;
        assert_eq!(status, StatusCode::NOT_FOUND);
        assert_eq!(body["error"]["code"], "unknown_account");
        let (status, body) = f
            .as_(
                "Ada",
                "POST",
                &format!("/api/v1/connections/{id}/access"),
                Some(json!({"account":"C:BOB"})),
            )
            .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(body["data"]["account"]["uuid"], "Bob");
        let (status, body) = f
            .as_(
                "Ada",
                "PUT",
                &format!("/api/v1/connections/{id}/policies"),
                Some(json!({"tool":"write","account":"c:bob","enabled":false})),
            )
            .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(body["data"]["account"]["id"], "c:bob");
        let (_, body) = f
            .as_(
                "Bob",
                "GET",
                &format!("/api/v1/connections/{id}/policies"),
                None,
            )
            .await;
        assert_eq!(body["data"].as_array().unwrap().len(), 1);
        let (_, body) = f
            .as_(
                "Ada",
                "GET",
                &format!("/api/v1/connections/{id}/access"),
                None,
            )
            .await;
        assert_eq!(body["data"][0]["account"]["id"], "c:bob");
        let (status, _) = f
            .as_(
                "Bob",
                "GET",
                &format!("/api/v1/connections/{id}/access"),
                None,
            )
            .await;
        assert_eq!(status, StatusCode::FORBIDDEN);
    }

    #[tokio::test]
    async fn names_prefer_the_callers_own_connection_and_ambiguity_lists_ids() {
        let f = people().await;
        for who in ["Ada", "Bob", "Cy"] {
            let (status, body) = f
                .as_(
                    who,
                    "POST",
                    "/api/v1/connections",
                    Some(connection("docs", "none", "")),
                )
                .await;
            assert_eq!(status, StatusCode::OK, "{body}");
            if who != "Ada" {
                let id = body["data"]["id"].as_str().unwrap().to_owned();
                f.as_(
                    who,
                    "POST",
                    &format!("/api/v1/connections/{id}/access"),
                    Some(json!({"account":"c:ada"})),
                )
                .await;
            }
        }
        // Names are unique per owner, not globally.
        let (status, _) = f
            .as_(
                "Ada",
                "POST",
                "/api/v1/connections",
                Some(connection("docs", "none", "")),
            )
            .await;
        assert_eq!(status, StatusCode::CONFLICT);
        let (status, body) = f.as_("Ada", "GET", "/api/v1/connections/docs", None).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(body["data"]["owner"]["id"], "c:ada");
        let (status, body) = f.as_("Bob", "GET", "/api/v1/connections/docs", None).await;
        assert_eq!(body["data"]["owner"]["id"], "c:bob", "{status}");
        // Scout sees none named docs; Cy sees only its own.
        let (status, _) = f
            .as_("Scout", "GET", "/api/v1/connections/docs", None)
            .await;
        assert_eq!(status, StatusCode::NOT_FOUND);
        let (_, body) = f.as_("Ada", "GET", "/api/v1/connections", None).await;
        let mine = body["data"]
            .as_array()
            .unwrap()
            .iter()
            .find(|c| c["owner"]["id"] == "c:ada")
            .unwrap()["id"]
            .as_str()
            .unwrap()
            .to_owned();
        f.as_(
            "Ada",
            "DELETE",
            &format!("/api/v1/connections/{mine}"),
            None,
        )
        .await;
        let (status, body) = f.as_("Ada", "GET", "/api/v1/connections/docs", None).await;
        assert_eq!(status, StatusCode::CONFLICT);
        assert_eq!(body["error"]["code"], "ambiguous_name");
        let message = body["error"]["message"].as_str().unwrap();
        assert!(
            message.contains("c:bob") && message.contains("c:cy"),
            "{message}"
        );
    }

    #[tokio::test]
    async fn custodians_inspect_and_disconnect_but_never_connect_a_silicons_provider_account() {
        let f = people().await;
        let (_, body) = f
            .as_(
                "Ada",
                "POST",
                "/api/v1/connections",
                Some(connection("personal", "per-user", "circle")),
            )
            .await;
        let personal = body["data"]["id"].as_str().unwrap().to_owned();
        let (_, body) = f
            .as_(
                "Ada",
                "POST",
                "/api/v1/connections",
                Some(connection("team", "shared", "circle")),
            )
            .await;
        let shared = body["data"]["id"].as_str().unwrap().to_owned();
        let secret = json!({"kind":"bearer","secret":"scout-provider-token"});
        // Scout (in Ada's circle) connects its own personal provider account.
        let (status, body) = f
            .as_(
                "Scout",
                "POST",
                &format!("/api/v1/connections/{personal}/account"),
                Some(secret.clone()),
            )
            .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(body["data"]["account"]["id"], "si:scout");
        // Its custodian sees it and can disconnect it.
        let (status, body) = f
            .as_(
                "Ada",
                "GET",
                &format!("/api/v1/connections/{personal}/account?account=si:scout"),
                None,
            )
            .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(
            (
                body["data"]["connected"].as_bool(),
                body["data"]["account"]["uuid"].as_str()
            ),
            (Some(true), Some("Scout"))
        );
        let (_, body) = f
            .as_(
                "Ada",
                "GET",
                &format!("/api/v1/connections/{personal}/account"),
                None,
            )
            .await;
        assert_eq!(
            body["data"]["connected"], false,
            "Ada's own personal account is separate"
        );
        // Nobody else can, and a Silicon in the same circle is not its custodian.
        for who in ["Bob", "Pilot"] {
            let (status, _) = f
                .as_(
                    who,
                    "GET",
                    &format!("/api/v1/connections/{personal}/account?account=si:scout"),
                    None,
                )
                .await;
            assert!(
                status == StatusCode::FORBIDDEN || status == StatusCode::NOT_FOUND,
                "{who}: {status}"
            );
        }
        let (status, _) = f
            .as_(
                "Ada",
                "DELETE",
                &format!("/api/v1/connections/{personal}/account?account=si:scout"),
                None,
            )
            .await;
        assert_eq!(status, StatusCode::OK);
        let (_, body) = f
            .as_(
                "Scout",
                "GET",
                &format!("/api/v1/connections/{personal}/account"),
                None,
            )
            .await;
        assert_eq!(body["data"]["connected"], false);
        // There is no way to connect one for the Silicon: a POST always connects the caller's own.
        let (_, body) = f
            .as_(
                "Ada",
                "POST",
                &format!("/api/v1/connections/{personal}/account"),
                Some(secret.clone()),
            )
            .await;
        assert_eq!(body["data"]["account"]["id"], "c:ada");
        let (_, body) = f
            .as_(
                "Scout",
                "GET",
                &format!("/api/v1/connections/{personal}/account"),
                None,
            )
            .await;
        assert_eq!(body["data"]["connected"], false);
        // A shared account is configured by managers only.
        let (status, _) = f
            .as_(
                "Scout",
                "POST",
                &format!("/api/v1/connections/{shared}/account"),
                Some(secret.clone()),
            )
            .await;
        assert_eq!(status, StatusCode::FORBIDDEN);
        let (status, body) = f
            .as_(
                "Ada",
                "POST",
                &format!("/api/v1/connections/{shared}/account"),
                Some(secret),
            )
            .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        let (_, body) = f
            .as_(
                "Scout",
                "GET",
                &format!("/api/v1/connections/{shared}/account"),
                None,
            )
            .await;
        assert_eq!(
            (
                body["data"]["connected"].as_bool(),
                body["data"]["account"]["id"].as_str()
            ),
            (Some(true), Some("c:ada"))
        );
    }

    #[tokio::test]
    async fn uuids_that_differ_only_in_case_name_different_accounts() {
        let f = people().await;
        // Silicon Accounts uuids are case-sensitive: these are two Carbons.
        f.carbon("zQo", "c:upper");
        f.carbon("zqo", "c:lower");
        let (_, body) = f
            .as_(
                "Ada",
                "POST",
                "/api/v1/connections",
                Some(connection("ada-tools", "none", "")),
            )
            .await;
        let id = body["data"]["id"].as_str().unwrap().to_owned();
        // Back to back, so the second resolution would hit a case-folded cache entry.
        for (input, id_of) in [("zQo", "c:upper"), ("zqo", "c:lower")] {
            let (status, body) = f
                .as_(
                    "Ada",
                    "POST",
                    &format!("/api/v1/connections/{id}/access"),
                    Some(json!({"account": input})),
                )
                .await;
            assert_eq!(status, StatusCode::OK, "{body}");
            assert_eq!(body["data"]["account"]["uuid"], input, "{body}");
            assert_eq!(body["data"]["account"]["id"], id_of, "{body}");
        }
        for uuid in ["zQo", "zqo"] {
            let grant = f
                .app
                .store
                .get::<GrantRecord>("grant", &grant_key(&id, uuid))
                .unwrap()
                .unwrap();
            assert_eq!(grant.account_uuid, uuid);
        }
        assert_eq!(
            f.app.accounts.resolve("Ada", "zqo").await.unwrap().uuid,
            "zqo"
        );
        assert_eq!(
            f.app.accounts.resolve("Ada", "zQo").await.unwrap().uuid,
            "zQo"
        );
        // Ids are not case-sensitive: C:UPPER is c:upper.
        assert_eq!(
            f.app.accounts.resolve("Ada", "C:UPPER").await.unwrap().uuid,
            "zQo"
        );
    }

    #[tokio::test]
    async fn naming_accounts_is_limited_per_caller() {
        let f = people().await;
        let (_, body) = f
            .as_(
                "Cy",
                "POST",
                "/api/v1/connections",
                Some(connection("cy-tools", "none", "")),
            )
            .await;
        let id = body["data"]["id"].as_str().unwrap().to_owned();
        let token = f.token("Cy");
        for n in 0..30 {
            let (status, body) = f
                .call(
                    "POST",
                    &format!("/api/v1/connections/{id}/access"),
                    Some(&token),
                    Some(json!({"account": format!("c:made-up-{n}")})),
                )
                .await;
            assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
        }
        let (status, body) = f
            .call(
                "POST",
                &format!("/api/v1/connections/{id}/access"),
                Some(&token),
                Some(json!({"account":"c:made-up-final"})),
            )
            .await;
        assert_eq!(status, StatusCode::TOO_MANY_REQUESTS);
        assert_eq!(body["error"]["code"], "too_many_lookups");
        // Another account is unaffected.
        let (_, body) = f
            .as_(
                "Ada",
                "POST",
                "/api/v1/connections",
                Some(connection("ada-tools", "none", "")),
            )
            .await;
        let ada = body["data"]["id"].as_str().unwrap().to_owned();
        assert_eq!(
            f.as_(
                "Ada",
                "POST",
                &format!("/api/v1/connections/{ada}/access"),
                Some(json!({"account":"c:bob"}))
            )
            .await
            .0,
            StatusCode::OK
        );
    }

    #[tokio::test]
    async fn accessible_exact_ids_win_and_hidden_ids_do_not_shadow_authorized_names() {
        let f = people().await;
        let ada = f.auth("Ada").await;
        let template = ConnectionRecord {
            name: "template".into(),
            owner_uuid: "Ada".into(),
            transport: "http".into(),
            url: Some("https://mcp.example/mcp".into()),
            auth_mode: "none".into(),
            visibility: "invited".into(),
            version: 1,
            ..Default::default()
        };
        let put = |c: &ConnectionRecord| {
            f.app
                .store
                .put(
                    "connection",
                    &c.id,
                    ENV,
                    &c.owner_uuid,
                    &c.owner_uuid,
                    Some(&c.name),
                    c,
                    Some(0),
                )
                .unwrap();
            let host = crate::hosts::HostRecord {
                host: crate::hosts::HostData {
                    id: c.id.clone(),
                    name: c.name.clone(),
                    owner_uuid: c.owner_uuid.clone(),
                    ..Default::default()
                },
                token_hash: "fixture".into(),
                ..Default::default()
            };
            f.app
                .store
                .put(
                    "host",
                    &c.id,
                    ENV,
                    &c.owner_uuid,
                    &c.owner_uuid,
                    Some(&c.name),
                    &host,
                    Some(0),
                )
                .unwrap();
        };
        // Records Ada cannot use: another owner's, and one never linked to an account.
        for (index, owner) in ["Bob", ""].into_iter().enumerate() {
            let selector = format!("aB{index}");
            put(&ConnectionRecord {
                id: selector.clone(),
                name: format!("hidden-{index}"),
                owner_uuid: owner.into(),
                ..template.clone()
            });
            let authorized = ConnectionRecord {
                id: uuid::Uuid::new_v4().to_string(),
                name: selector.clone(),
                ..template.clone()
            };
            put(&authorized);
            assert_eq!(
                resolve(&f.app, &ada.account, &selector, false)
                    .await
                    .unwrap()
                    .0
                    .id,
                authorized.id
            );
            assert_eq!(
                resolve(&f.app, &ada.account, &authorized.id, true)
                    .await
                    .unwrap()
                    .0
                    .id,
                authorized.id
            );
            assert_eq!(
                crate::hosts::resolve(&f.app, &ada.account, &selector)
                    .await
                    .unwrap()
                    .0
                    .host
                    .id,
                authorized.id
            );
        }
        let exact = ConnectionRecord {
            id: "c9Z".into(),
            name: "exact-id".into(),
            ..template.clone()
        };
        let named = ConnectionRecord {
            id: "b8Y".into(),
            name: exact.id.clone(),
            ..template
        };
        put(&exact);
        put(&named);
        assert_eq!(
            resolve(&f.app, &ada.account, "c9Z", true)
                .await
                .unwrap()
                .0
                .id,
            exact.id
        );
        assert_eq!(
            resolve(&f.app, &ada.account, "b8Y", true)
                .await
                .unwrap()
                .0
                .id,
            named.id
        );
        assert_eq!(
            crate::hosts::resolve(&f.app, &ada.account, "c9Z")
                .await
                .unwrap()
                .0
                .host
                .id,
            exact.id
        );
        assert_eq!(
            crate::hosts::resolve(&f.app, &ada.account, "b8Y")
                .await
                .unwrap()
                .0
                .host
                .id,
            named.id
        );
    }

    #[tokio::test]
    async fn records_not_linked_to_an_account_are_visible_to_nobody() {
        let f = people().await;
        let legacy = json!({"id":"aB0","name":"legacy","description":"","org_id":"tos","owner_id":"c:ada","environment":"production","transport":"http","url":"https://example.com/mcp","host_id":null,"command":null,"args":[],"auth_mode":"none","visibility":"org","status":"ready","can_manage":true,"account":null,"created_at":1,"updated_at":1,"version":1});
        f.app
            .store
            .put(
                "connection",
                "aB0",
                "production",
                "tos",
                "c:ada",
                Some("legacy"),
                &legacy,
                Some(0),
            )
            .unwrap();
        for who in ["Ada", "Scout", "Bob"] {
            assert!(ids(&f, who).await.is_empty());
            let (status, _) = f.as_(who, "GET", "/api/v1/connections/aB0", None).await;
            assert_eq!(status, StatusCode::NOT_FOUND);
        }
        // A typed write keeps every field of the older shape.
        let mut record = f
            .app
            .store
            .get::<ConnectionRecord>("connection", "aB0")
            .unwrap()
            .unwrap();
        record.description = "edited".into();
        f.app
            .store
            .put(
                "connection",
                "aB0",
                "production",
                "tos",
                "c:ada",
                Some("legacy"),
                &record,
                None,
            )
            .unwrap();
        let raw: Value = f.app.store.get("connection", "aB0").unwrap().unwrap();
        assert_eq!(raw["owner_id"], "c:ada");
        assert_eq!(raw["org_id"], "tos");
        assert_eq!(raw["description"], "edited");
    }
}
