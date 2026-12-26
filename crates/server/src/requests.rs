//! Permission requests: a Carbon or Silicon asks to use named tools of a connection
//! it can find, and whoever manages the connection approves or rejects each one.
//! An approval is an ordinary grant limited to those tools (see `connections`).
//!
//! Who can find a connection to ask about: the owner's circle (so a Silicon can ask
//! its custodian), members of the organization that owns it, and accounts that
//! already have some of its tools.
//!
//! Every Silicon can also ask anybody for one of their services (Gmail) by name. It
//! learns nothing about their connections; they may connect the service only when
//! they answer, and the request gets its connection then.
use crate::{
    accounts,
    accounts::AccountRow,
    auth::{Auth, Live},
    connections::{self as con, Access, ConnectionRecord, GrantRecord, grant_key},
    error::{Error, Result},
    organizations::{self, is_group, org_of},
    services::{self, GROUP},
    state::{App, hash, id, now},
    store::ENV,
    ting::Notice,
};
use axum::{
    Json,
    extract::{Path, State},
};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use silicon_connect_core::{
    DecisionInput, Permission, PermissionRequest, RequestInput, Requestable, RequestedTool,
};
use std::collections::{BTreeMap, BTreeSet};

/// Asks for every tool, now and later.
pub const EVERY_TOOL: &str = "*";
const MAX_TOOLS: usize = 50;
/// Unanswered service requests one account may have, over everybody it asks.
const MAX_PENDING: usize = 20;
/// Service requests one account may send the same person in a day.
const MAX_PER_DAY: usize = 10;

#[derive(Clone, Serialize, Deserialize)]
pub struct RequestRecord {
    pub id: String,
    /// For a service: whose, and which. Such a request has no connection until it is
    /// approved.
    #[serde(default)]
    pub owner_uuid: Option<String>,
    #[serde(default)]
    pub service: Option<String>,
    pub connection_id: String,
    pub connection_name: String,
    pub requester_uuid: String,
    pub tools: Vec<RequestedTool>,
    pub reason: String,
    pub status: String,
    #[serde(default)]
    pub note: String,
    #[serde(default)]
    pub decided_by: Option<String>,
    pub created_at: i64,
    pub updated_at: i64,
    /// The newest batch of Tings about it; older undelivered ones are dropped.
    #[serde(default)]
    pub notification_id: String,
}

/// The tools `who` already has on `c`, when it may ask for more. `None` when it
/// cannot find the connection or already may use every enabled tool.
async fn askable(
    app: &App,
    c: &ConnectionRecord,
    who: &AccountRow,
) -> Result<Option<BTreeSet<String>>> {
    if let Some(access) = con::access(app, c, who).await? {
        return con::scope(app, c, who, access);
    }
    let finds = if is_group(&c.owner_uuid) {
        who.organization
            .as_ref()
            .is_some_and(|ctx| ctx.belongs(&c.owner_uuid))
    } else {
        match app.store.account(&c.owner_uuid)? {
            Some(owner) if owner.active() => crate::accounts::same_circle(app, who, &owner).await,
            _ => false,
        }
    };
    Ok(finds.then(BTreeSet::new))
}
pub async fn requestable(State(app): State<App>, a: Auth) -> Result<Json<Value>> {
    let mut out = Vec::new();
    for c in app
        .store
        .list::<ConnectionRecord>("connection", Some(ENV))?
    {
        if let Some(allowed) = askable(&app, &c, &a.account).await? {
            out.push(Requestable {
                owner: con::owner_view(&app, &c, &a.account),
                tools: con::known_tools(&app, &c.id)?,
                allowed_tools: Some(allowed.into_iter().collect()),
                id: c.id,
                name: c.name,
                description: c.description,
            });
        }
    }
    Ok(Json(json!({"data": out})))
}

/// Everybody who can answer a request on `c`, to be told about it.
async fn deciders(app: &App, a: &Auth, c: &ConnectionRecord) -> Result<Vec<String>> {
    let mut out = BTreeSet::new();
    if is_group(&c.owner_uuid) {
        out.insert(c.created_by.clone());
        out.extend(admins(app, a, &c.owner_uuid).await);
    } else {
        out.insert(c.owner_uuid.clone());
    }
    out.extend(
        app.store
            .list::<GrantRecord>("grant", None)?
            .into_iter()
            .filter(|g| g.connection_id == c.id && g.role == "manage" && !is_group(&g.account_uuid))
            .map(|g| g.account_uuid),
    );
    // shortcut: a team or organization with the manage role sees the request but gets
    // no Ting; add its members when somebody misses one.
    for uuid in out.clone() {
        out.extend(custodian(app, &uuid)?);
    }
    out.remove(a.uuid());
    out.remove("");
    Ok(out.into_iter().take(50).collect())
}
/// The admins of a team or organization that `a` belongs to. Telling them is best effort;
/// what they are asked reaches all of them.
pub async fn admins(app: &App, a: &Auth, group: &str) -> Vec<String> {
    let Ok(detail) = organizations::detail(app, a, org_of(group)).await else {
        return vec![];
    };
    let teams = detail.teams.into_iter();
    (detail.members.into_iter())
        .filter(|m| m.admin)
        .map(|m| m.account.uuid)
        .chain(
            teams
                .filter(|t| group.rsplit('/').next() == Some(t.id.as_str()))
                .flat_map(|t| t.admins),
        )
        .collect()
}
/// Who looks after `uuid` when it is a Silicon: they decide for it, so they hear too.
pub fn custodian(app: &App, uuid: &str) -> Result<Option<String>> {
    Ok(app
        .store
        .account(uuid)?
        .filter(|row| row.is_silicon())
        .and_then(|row| row.custodian_uuid))
}

/// A connection the caller can use or ask about, by id or name.
async fn find(app: &App, who: &AccountRow, selector: &str) -> Result<ConnectionRecord> {
    let mut found: Vec<ConnectionRecord> = Vec::new();
    for c in app
        .store
        .list::<ConnectionRecord>("connection", Some(ENV))?
    {
        if (c.id == selector || c.name == selector)
            && (askable(app, &c, who).await?.is_some()
                || con::access(app, &c, who).await?.is_some())
        {
            if c.id == selector {
                return Ok(c);
            }
            found.push(c);
        }
    }
    if found.len() > 1 {
        let ids: Vec<_> = found.iter().map(|c| c.id.as_str()).collect();
        return Err(Error::new(
            409,
            "ambiguous_name",
            format!(
                "More than one connection is named `{selector}`: {}.",
                ids.join(", ")
            ),
            "Use the connection ID shown by silicon-connect request available.",
        ));
    }
    found.pop().ok_or_else(Error::missing)
}
pub async fn create(
    State(app): State<App>,
    Live(a): Live,
    Json(input): Json<RequestInput>,
) -> Result<Json<Value>> {
    let reason = reason(&input.reason)?;
    if let Some(slug) = input.service.clone() {
        return ask(&app, a, &slug, input, reason).await;
    }
    if input.from.is_some() || !input.permissions.is_empty() {
        return Err(Error::bad(
            "Name the service too, such as gmail, or ask for tools of a connection.",
        ));
    }
    let c = find(&app, &a.account, &input.connection).await?;
    let Some(allowed) = askable(&app, &c, &a.account).await? else {
        return Err(Error::new(
            409,
            "already_allowed",
            "You can already use every tool of this connection.",
            "Call the tool. If it is turned off, ask the owner to turn it on.",
        ));
    };
    if blocked(&app, &c.owner_uuid, a.uuid())? {
        return Err(refused());
    }
    let mut names = con::tool_names(input.tools, MAX_TOOLS)?;
    if names.iter().any(|n| n == EVERY_TOOL) {
        names = vec![EVERY_TOOL.into()];
    }
    services::check_names(&app, &c, &names)?;
    let permissions = match services::of(&app, &c)? {
        Some(offer) => services::permissions(&app, &c, &offer)?,
        None => vec![],
    };
    let known = con::known_tools(&app, &c.id)?;
    let mut tools = Vec::new();
    for tool in names {
        if let Some(permission) = permissions
            .iter()
            .find(|p| tool.strip_prefix(GROUP) == Some(p.id.as_str()))
        {
            tools.push(requested(permission));
            continue;
        }
        if allowed.contains(&tool) {
            return Err(Error::new(
                409,
                "already_allowed",
                format!("You can already use {tool}."),
                "Leave it out and ask only for tools you do not have.",
            ));
        }
        let summary = known.iter().find(|t| t.name == tool);
        if tool != EVERY_TOOL {
            if summary.is_none() && !known.is_empty() {
                return Err(Error::bad(format!(
                    "{} has no tool named {tool}. Run silicon-connect request available to see its tools.",
                    c.name
                )));
            }
            if !con::tool_enabled(&app, &c, a.uuid(), &tool)? {
                return Err(turned_off(&tool));
            }
        }
        tools.push(RequestedTool {
            status: "pending".into(),
            description: summary.map(|t| t.description.clone()).unwrap_or_default(),
            read_only: summary.and_then(|t| t.read_only),
            name: String::new(),
            tool,
        });
    }
    let recipients = deciders(&app, &a, &c).await?;
    let lock = app.lock(&format!("connection:{}", c.id));
    let _guard = lock.lock().await;
    if let Some(open) = app
        .store
        .list::<RequestRecord>("request", None)?
        .into_iter()
        .find(|r| r.connection_id == c.id && r.requester_uuid == a.uuid() && r.status == "pending")
    {
        return Err(Error::new(
            409,
            "request_pending",
            format!(
                "Your request {} for this connection is still waiting for an answer.",
                open.id
            ),
            "Wait for the answer, or cancel that request before sending a new one.",
        ));
    }
    let record = RequestRecord {
        connection_id: c.id.clone(),
        connection_name: c.name.clone(),
        ..fresh(&a, tools, reason)
    };
    send(&app, a, record, Some(&c), &recipients)
}
fn reason(text: &str) -> Result<String> {
    let reason = text.trim();
    if reason.is_empty()
        || reason.len() > 1000
        || reason.chars().any(|c| c.is_control() && c != '\n')
    {
        return Err(Error::bad(
            "Say why you need this in 1–1000 characters. The owner reads it before deciding.",
        ));
    }
    Ok(reason.into())
}
fn requested(permission: &Permission) -> RequestedTool {
    RequestedTool {
        tool: format!("{GROUP}{}", permission.id),
        name: permission.name.clone(),
        description: permission.description.clone(),
        read_only: None,
        status: "pending".into(),
    }
}
fn fresh(a: &Auth, tools: Vec<RequestedTool>, reason: String) -> RequestRecord {
    RequestRecord {
        id: id(),
        owner_uuid: None,
        service: None,
        connection_id: String::new(),
        connection_name: String::new(),
        requester_uuid: a.uuid().into(),
        tools,
        reason,
        status: "pending".into(),
        note: String::new(),
        decided_by: None,
        created_at: now(),
        updated_at: now(),
        notification_id: id(),
    }
}
fn send(
    app: &App,
    a: Auth,
    record: RequestRecord,
    c: Option<&ConnectionRecord>,
    recipients: &[String],
) -> Result<Json<Value>> {
    app.store.transaction(|tx| {
        tx.insert(
            "request",
            &record.id,
            a.uuid(),
            a.uuid(),
            &serde_json::to_value(&record)?,
        )?;
        notice(
            app,
            &record,
            a.uuid(),
            a.account.label(),
            "permissionRequested",
        )
        .queue(
            app,
            tx,
            "request",
            &record.id,
            &record.notification_id,
            recipients,
        )
    })?;
    let view = view(app, &record, c, &a.account, false);
    crate::ting::ensure(app, a);
    Ok(Json(json!({"data": view})))
}
/// Ask somebody for one of their services.
async fn ask(
    app: &App,
    a: Auth,
    slug: &str,
    input: RequestInput,
    reason: String,
) -> Result<Json<Value>> {
    if !input.connection.is_empty() || !input.tools.is_empty() {
        return Err(Error::bad(
            "Ask for permissions of a service, or for tools of a connection, not both.",
        ));
    }
    let offer = services::find(app, slug)?.ok_or_else(|| services::unknown(slug))?;
    if offer.def.url.is_none() {
        return Err(Error::new(
            409,
            "service_not_ready",
            format!("Nobody can connect {} yet.", offer.def.name),
            &format!("Ask for it to be added: silicon-connect service request {slug}."),
        ));
    }
    let owner = services::asked(app, &a, input.from.as_deref()).await?;
    if blocked(app, &owner.uuid, a.uuid())? {
        return Err(refused());
    }
    let mut permissions = offer.def.permissions.clone();
    if !offer.def.ungrouped.is_empty() && !permissions.is_empty() {
        permissions.push(services::other(offer.def.ungrouped.clone()));
    }
    if let Some(id) = input
        .permissions
        .iter()
        .find(|id| !permissions.iter().any(|p| p.id == **id))
    {
        return Err(services::unknown_permission(
            &offer.def.name,
            id,
            &permissions,
        ));
    }
    if !input.permissions.is_empty() {
        permissions.retain(|p| input.permissions.contains(&p.id));
    }
    let lock = app.lock(&format!("asks:{}", owner.uuid));
    let _guard = lock.lock().await;
    // A service without permissions is asked for as a whole.
    let everything = permissions.is_empty();
    for c in services::connections_of(app, &owner.uuid, slug)? {
        if c.auth_mode == "per-user" {
            continue;
        }
        if let Some(access) = con::access(app, &c, &a.account).await? {
            if let Some(tools) = con::scope(app, &c, &a.account, access)? {
                permissions
                    .retain(|p| p.tools.is_empty() || !p.tools.iter().all(|t| tools.contains(t)));
                if everything || !permissions.is_empty() {
                    continue;
                }
            }
            return Err(Error::new(
                409,
                "already_allowed",
                format!("You already have this access to {}.", offer.def.name),
                &format!("Use the connection {}.", c.id),
            ));
        }
    }
    let sent: Vec<_> = app
        .store
        .list::<RequestRecord>("request", None)?
        .into_iter()
        .filter(|r| r.requester_uuid == a.uuid() && r.service.is_some())
        .collect();
    let to_owner = |r: &&RequestRecord| r.owner_uuid.as_deref() == Some(owner.uuid.as_str());
    let pending = |r: &&RequestRecord| r.status == "pending";
    if let Some(open) = sent
        .iter()
        .filter(to_owner)
        .filter(pending)
        .find(|r| r.service.as_deref() == Some(slug))
    {
        return Err(Error::new(
            409,
            "request_pending",
            format!(
                "Your request {} for this service is still waiting for an answer.",
                open.id
            ),
            &format!(
                "Give them its page: {}/requests/{}. Or cancel it before sending a new one.",
                app.config.web_url, open.id
            ),
        ));
    }
    let today = now() - 86400;
    if sent.iter().filter(pending).count() >= MAX_PENDING
        || sent
            .iter()
            .filter(to_owner)
            .filter(|r| r.created_at > today)
            .count()
            >= MAX_PER_DAY
    {
        return Err(Error::new(
            429,
            "too_many_requests",
            "You have asked for a lot already.",
            "Wait for answers, or try again tomorrow.",
        ));
    }
    let tools = if everything {
        vec![RequestedTool {
            tool: EVERY_TOOL.into(),
            status: "pending".into(),
            ..Default::default()
        }]
    } else {
        permissions.iter().map(requested).collect()
    };
    let record = RequestRecord {
        owner_uuid: Some(owner.uuid.clone()),
        service: Some(slug.into()),
        connection_name: offer.def.name,
        ..fresh(&a, tools, reason)
    };
    let mut recipients = vec![owner.uuid.clone()];
    recipients.extend(custodian(app, &owner.uuid)?.filter(|uuid| uuid != a.uuid()));
    send(app, a, record, None, &recipients)
}
/// The request of `requester` for a service of `owner` that nobody answered yet.
pub fn waiting(
    app: &App,
    requester: &str,
    owner: &str,
    slug: &str,
) -> Result<Option<RequestRecord>> {
    Ok(app
        .store
        .list::<RequestRecord>("request", None)?
        .into_iter()
        .find(|r| {
            r.requester_uuid == requester
                && r.owner_uuid.as_deref() == Some(owner)
                && r.service.as_deref() == Some(slug)
                && r.status == "pending"
        }))
}
/// `owner` told us to refuse what this account asks for.
pub fn block_key(owner: &str, account: &str) -> String {
    hash(&json!([owner, account]).to_string())
}
fn blocked(app: &App, owner: &str, account: &str) -> Result<bool> {
    Ok(app
        .store
        .get::<Value>("ask_block", &block_key(owner, account))?
        .is_some())
}
fn refused() -> Error {
    Error::new(
        403,
        "requests_refused",
        "They do not take requests from you.",
        "Do not ask again. They can still give you access themselves.",
    )
}
fn turned_off(tool: &str) -> Error {
    Error::new(
        409,
        "tool_disabled",
        format!("{tool} is turned off on this connection."),
        "A manager can turn it on in the connection's tools, then approve the request.",
    )
}
fn notice<'a>(
    app: &App,
    r: &RequestRecord,
    sender: &'a str,
    label: &str,
    event: &'a str,
) -> Notice<'a> {
    let (message, status) = if event == "permissionRequested" {
        (&r.reason, "pending")
    } else {
        (&r.note, r.status.as_str())
    };
    Notice {
        event,
        sender,
        data: json!({
            "resource_id": r.id,
            "name": r.connection_name,
            "url": format!("{}/requests/{}", app.config.web_url, r.id),
            "account": label,
            "tools": r.tools.iter().map(|t| &t.tool).collect::<Vec<_>>(),
            "message": message,
            "status": status,
        }),
    }
}
fn view(
    app: &App,
    r: &RequestRecord,
    c: Option<&ConnectionRecord>,
    who: &AccountRow,
    can_decide: bool,
) -> PermissionRequest {
    PermissionRequest {
        id: r.id.clone(),
        url: format!("{}/requests/{}", app.config.web_url, r.id),
        service: r.service.clone(),
        connection_id: r.connection_id.clone(),
        connection_name: match c {
            Some(c) if r.service.is_none() => c.name.clone(),
            _ => r.connection_name.clone(),
        },
        owner: match (&r.owner_uuid, c) {
            (Some(uuid), _) => accounts::reference(app, uuid),
            (None, Some(c)) => con::owner_view(app, c, who),
            (None, None) => Default::default(),
        },
        requester: crate::accounts::reference(app, &r.requester_uuid),
        tools: r.tools.clone(),
        reason: r.reason.clone(),
        status: r.status.clone(),
        note: r.note.clone(),
        decided_by: r
            .decided_by
            .as_deref()
            .map(|uuid| crate::accounts::reference(app, uuid)),
        created_at: r.created_at,
        updated_at: r.updated_at,
        can_decide,
    }
}
/// The requests the caller sent, and those on connections it manages.
pub async fn list(State(app): State<App>, a: Auth) -> Result<Json<Value>> {
    let mut managed: BTreeMap<String, Option<(ConnectionRecord, bool)>> = BTreeMap::new();
    let mut out = Vec::new();
    for r in app.store.list::<RequestRecord>("request", None)? {
        if let Some(owner) = &r.owner_uuid {
            let decides = answers_for(&app, &a.account, owner).await?;
            if decides || r.requester_uuid == a.uuid() {
                let can_decide = decides && r.status == "pending";
                out.push(view(&app, &r, None, &a.account, can_decide));
            }
            continue;
        }
        if !managed.contains_key(&r.connection_id) {
            let entry = match app
                .store
                .get::<ConnectionRecord>("connection", &r.connection_id)?
            {
                Some(c) => {
                    let manages = con::access(&app, &c, &a.account)
                        .await?
                        .is_some_and(Access::manages);
                    Some((c, manages))
                }
                None => None,
            };
            managed.insert(r.connection_id.clone(), entry);
        }
        if let Some(Some((c, manages))) = managed.get(&r.connection_id)
            && (*manages || r.requester_uuid == a.uuid())
        {
            out.push(view(
                &app,
                &r,
                Some(c),
                &a.account,
                *manages && r.status == "pending",
            ));
        }
    }
    out.truncate(500);
    Ok(Json(json!({"data": out})))
}
/// Whether `who` answers what `owner` is asked: the owner, or a Silicon's custodian.
pub async fn answers_for(app: &App, who: &AccountRow, owner: &str) -> Result<bool> {
    if who.uuid == owner {
        return Ok(true);
    }
    match app.store.account(owner)? {
        Some(owner) => Ok(accounts::looks_after(app, who, &owner).await),
        None => Ok(false),
    }
}
async fn load(
    app: &App,
    who: &AccountRow,
    id: &str,
) -> Result<(RequestRecord, Option<ConnectionRecord>, bool)> {
    let r = app
        .store
        .get::<RequestRecord>("request", id)?
        .ok_or_else(Error::missing)?;
    if let Some(owner) = &r.owner_uuid {
        let decides = answers_for(app, who, owner).await?;
        if !decides && r.requester_uuid != who.uuid {
            return Err(Error::missing());
        }
        return Ok((r, None, decides));
    }
    let c = app
        .store
        .get::<ConnectionRecord>("connection", &r.connection_id)?
        .ok_or_else(Error::missing)?;
    let manages = con::access(app, &c, who)
        .await?
        .is_some_and(Access::manages);
    if !manages && r.requester_uuid != who.uuid {
        return Err(Error::missing());
    }
    Ok((r, Some(c), manages))
}
/// Changes to a request take turns under this name.
fn lock_name(r: &RequestRecord) -> String {
    match &r.owner_uuid {
        Some(owner) => format!("asks:{owner}"),
        None => format!("connection:{}", r.connection_id),
    }
}
pub async fn get(State(app): State<App>, a: Auth, Path(id): Path<String>) -> Result<Json<Value>> {
    let (r, c, manages) = load(&app, &a.account, &id).await?;
    let can_decide = manages && r.status == "pending";
    Ok(Json(
        json!({"data": view(&app, &r, c.as_ref(), &a.account, can_decide)}),
    ))
}
fn closed() -> Error {
    Error::new(
        409,
        "request_closed",
        "This request was already answered or cancelled.",
        "Refresh it to see the outcome. A new request can be sent at any time.",
    )
}
/// The connection that an approved request for a service will use.
async fn chosen(
    app: &App,
    who: &AccountRow,
    r: &RequestRecord,
    selector: Option<&str>,
) -> Result<ConnectionRecord> {
    let (Some(owner), Some(slug)) = (&r.owner_uuid, &r.service) else {
        return Err(Error::internal());
    };
    let row = app.store.account(owner)?.ok_or_else(Error::missing)?;
    for c in services::connections_of(app, owner, slug)? {
        if c.auth_mode != "per-user"
            && selector.is_none_or(|s| c.id == s || c.name == s)
            && con::account_status(app, &c, &row)?.connected
            && con::access(app, &c, who)
                .await?
                .is_some_and(Access::manages)
        {
            return Ok(c);
        }
    }
    Err(Error::new(
        409,
        "service_not_connected",
        format!("Connect {} first, then allow this.", r.connection_name),
        &format!("Connect it: silicon-connect service connect {slug}."),
    ))
}
pub async fn decide(
    State(app): State<App>,
    Live(a): Live,
    Path(id): Path<String>,
    Json(input): Json<DecisionInput>,
) -> Result<Json<Value>> {
    let (r, _, _) = load(&app, &a.account, &id).await?;
    let lock = app.lock(&lock_name(&r));
    let _guard = lock.lock().await;
    let (mut r, c, manages) = load(&app, &a.account, &id).await?;
    if !manages {
        return Err(Error::new(
            403,
            "access_denied",
            "Only whoever was asked can answer this request.",
            "Wait for the owner's answer.",
        ));
    }
    if r.status != "pending" {
        return Err(closed());
    }
    let note = input.note.trim();
    if note.len() > 1000 || note.chars().any(|c| c.is_control() && c != '\n') {
        return Err(Error::bad("Keep the note under 1000 characters."));
    }
    let mut approved = Vec::new();
    let mut decisions = input.decisions;
    if decisions.is_empty() {
        return Err(Error::bad("Approve or reject at least one requested tool."));
    }
    let approves = decisions.values().any(|approve| *approve);
    if input.block && approves {
        return Err(Error::bad(
            "Either allow something or refuse further requests, not both.",
        ));
    }
    let mut guard = None;
    let c = match c {
        Some(c) => Some(c),
        None if approves => {
            let c = chosen(&app, &a.account, &r, input.connection.as_deref()).await?;
            guard = Some(app.lock(&format!("connection:{}", c.id)).lock_owned().await);
            // It may have been deleted while we waited.
            let (c, access) = con::resolve(&app, &a.account, &c.id, true).await?;
            if !access.manages() {
                return Err(Error::denied());
            }
            Some(c)
        }
        None => None,
    };
    for item in &mut r.tools {
        let Some(approve) = decisions.remove(&item.tool) else {
            continue;
        };
        if item.status != "pending" {
            return Err(closed());
        }
        if approve {
            if let Some(c) = &c
                && item.tool != EVERY_TOOL
                && !item.tool.starts_with(GROUP)
                && !con::tool_enabled(&app, c, &r.requester_uuid, &item.tool)?
            {
                return Err(turned_off(&item.tool));
            }
            approved.push(item.tool.clone());
        }
        item.status = if approve { "approved" } else { "rejected" }.into();
    }
    if let Some(other) = decisions.keys().next() {
        return Err(Error::bad(format!("{other} is not part of this request.")));
    }
    let count = |status: &str| r.tools.iter().filter(|t| t.status == status).count();
    r.status = match (count("pending"), count("approved"), count("rejected")) {
        (1.., _, _) => "pending",
        (_, _, 0) => "approved",
        (_, 0, _) => "rejected",
        _ => "partly_approved",
    }
    .into();
    r.note = note.into();
    r.decided_by = Some(a.uuid().into());
    r.updated_at = now();
    r.notification_id = crate::state::id();
    if let Some(c) = &c
        && !approved.is_empty()
    {
        // A crash after this and before the request is saved leaves it pending with
        // the grant in place; answering again gives the same result.
        let key = grant_key(&c.id, &r.requester_uuid);
        let existing = app.store.get::<GrantRecord>("grant", &key)?;
        let tools = if approved.iter().any(|t| t == EVERY_TOOL) {
            None
        } else {
            match &existing {
                Some(grant) => grant.tools.clone().map(|mut tools| {
                    tools.extend(approved);
                    tools.sort();
                    tools.dedup();
                    tools
                }),
                None => Some(approved),
            }
        };
        let grant = GrantRecord {
            connection_id: c.id.clone(),
            account_uuid: r.requester_uuid.clone(),
            group_name: String::new(),
            role: existing.as_ref().map_or("use".into(), |g| g.role.clone()),
            tools,
            created_at: now(),
            created_by: Some(a.uuid().into()),
            other: Map::new(),
        };
        con::give(&app, c, a.uuid(), grant, existing, false)?;
        r.connection_id.clone_from(&c.id);
    }
    drop(guard);
    let owner = r
        .owner_uuid
        .clone()
        .or(c.as_ref().map(|c| c.owner_uuid.clone()));
    if input.block
        && let Some(owner) = owner
    {
        app.store.put(
            "ask_block",
            &block_key(&owner, &r.requester_uuid),
            ENV,
            &owner,
            &owner,
            None,
            &json!(now()),
            None,
        )?;
    }
    let recipients = [r.requester_uuid.clone()];
    app.store.transaction(|tx| {
        tx.replace("request", &r.id, &r.requester_uuid, &r)?;
        notice(&app, &r, a.uuid(), a.account.label(), "permissionDecided").queue(
            &app,
            tx,
            "request",
            &r.id,
            &r.notification_id,
            &recipients,
        )
    })?;
    Ok(Json(
        json!({"data": view(&app, &r, c.as_ref(), &a.account, r.status == "pending")}),
    ))
}
/// Withdraw a request that has not been answered yet.
pub async fn cancel(
    State(app): State<App>,
    a: Auth,
    Path(id): Path<String>,
) -> Result<Json<Value>> {
    let (r, _, _) = load(&app, &a.account, &id).await?;
    let lock = app.lock(&lock_name(&r));
    let _guard = lock.lock().await;
    let (mut r, c, _) = load(&app, &a.account, &id).await?;
    if r.requester_uuid != a.uuid() {
        return Err(Error::new(
            403,
            "access_denied",
            "Only whoever sent a request can cancel it.",
            "Reject it instead.",
        ));
    }
    if r.status != "pending" {
        return Err(closed());
    }
    r.status = "cancelled".into();
    r.updated_at = now();
    r.notification_id.clear();
    app.store
        .transaction(|tx| tx.replace("request", &r.id, &r.requester_uuid, &r))?;
    Ok(Json(
        json!({"data": view(&app, &r, c.as_ref(), &a.account, false)}),
    ))
}
