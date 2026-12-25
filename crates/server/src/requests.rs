//! Permission requests: a Carbon or Silicon asks to use named tools of a connection
//! it can find, and whoever manages the connection approves or rejects each one.
//! An approval is an ordinary grant limited to those tools (see `connections`).
//!
//! Who can find a connection to ask about: the owner's circle (so a Silicon can ask
//! its custodian), members of the organization that owns it, and accounts that
//! already have some of its tools.
use crate::{
    accounts::AccountRow,
    auth::{Auth, Live},
    connections::{self as con, Access, ConnectionRecord, GrantRecord, grant_key},
    error::{Error, Result},
    organizations::{self, is_group, org_of},
    state::{App, id, now},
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
    DecisionInput, PermissionRequest, RequestInput, Requestable, RequestedTool,
};
use std::collections::{BTreeMap, BTreeSet};

/// Asks for every tool, now and later.
pub const EVERY_TOOL: &str = "*";
const MAX_TOOLS: usize = 50;

#[derive(Clone, Serialize, Deserialize)]
pub struct RequestRecord {
    pub id: String,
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
        // Telling the admins is best effort; the request itself reaches all of them.
        if let Ok(detail) = organizations::detail(app, a, org_of(&c.owner_uuid)).await {
            out.extend(
                detail
                    .members
                    .iter()
                    .filter(|m| m.admin)
                    .map(|m| m.account.uuid.clone()),
            );
            out.extend(
                detail
                    .teams
                    .into_iter()
                    .filter(|t| c.owner_uuid.rsplit('/').next() == Some(t.id.as_str()))
                    .flat_map(|t| t.admins),
            );
        }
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
    let c = find(&app, &a.account, &input.connection).await?;
    let Some(allowed) = askable(&app, &c, &a.account).await? else {
        return Err(Error::new(
            409,
            "already_allowed",
            "You can already use every tool of this connection.",
            "Call the tool. If it is turned off, ask the owner to turn it on.",
        ));
    };
    let reason = input.reason.trim();
    if reason.is_empty()
        || reason.len() > 1000
        || reason.chars().any(|c| c.is_control() && c != '\n')
    {
        return Err(Error::bad(
            "Say why you need this in 1–1000 characters. The owner reads it before deciding.",
        ));
    }
    let mut names = con::tool_names(input.tools, MAX_TOOLS)?;
    if names.iter().any(|n| n == EVERY_TOOL) {
        names = vec![EVERY_TOOL.into()];
    }
    let known = con::known_tools(&app, &c.id)?;
    let mut tools = Vec::new();
    for tool in names {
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
    let batch = id();
    let record = RequestRecord {
        id: id(),
        connection_id: c.id.clone(),
        connection_name: c.name.clone(),
        requester_uuid: a.uuid().into(),
        tools,
        reason: reason.into(),
        status: "pending".into(),
        note: String::new(),
        decided_by: None,
        created_at: now(),
        updated_at: now(),
        notification_id: batch.clone(),
    };
    app.store.transaction(|tx| {
        tx.insert(
            "request",
            &record.id,
            a.uuid(),
            a.uuid(),
            &serde_json::to_value(&record)?,
        )?;
        notice(
            &app,
            &record,
            a.uuid(),
            a.account.label(),
            "permissionRequested",
        )
        .queue(&app, tx, "request", &record.id, &batch, &recipients)
    })?;
    let view = view(&app, &record, &c, &a.account, false);
    crate::ting::ensure(&app, a);
    Ok(Json(json!({"data": view})))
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
    c: &ConnectionRecord,
    who: &AccountRow,
    can_decide: bool,
) -> PermissionRequest {
    PermissionRequest {
        id: r.id.clone(),
        connection_id: c.id.clone(),
        connection_name: c.name.clone(),
        owner: con::owner_view(app, c, who),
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
                c,
                &a.account,
                *manages && r.status == "pending",
            ));
        }
    }
    out.truncate(500);
    Ok(Json(json!({"data": out})))
}
async fn load(
    app: &App,
    who: &AccountRow,
    id: &str,
) -> Result<(RequestRecord, ConnectionRecord, bool)> {
    let r = app
        .store
        .get::<RequestRecord>("request", id)?
        .ok_or_else(Error::missing)?;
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
    Ok((r, c, manages))
}
pub async fn get(State(app): State<App>, a: Auth, Path(id): Path<String>) -> Result<Json<Value>> {
    let (r, c, manages) = load(&app, &a.account, &id).await?;
    let can_decide = manages && r.status == "pending";
    Ok(Json(
        json!({"data": view(&app, &r, &c, &a.account, can_decide)}),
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
pub async fn decide(
    State(app): State<App>,
    Live(a): Live,
    Path(id): Path<String>,
    Json(input): Json<DecisionInput>,
) -> Result<Json<Value>> {
    let (r, _, _) = load(&app, &a.account, &id).await?;
    let lock = app.lock(&format!("connection:{}", r.connection_id));
    let _guard = lock.lock().await;
    let (mut r, c, manages) = load(&app, &a.account, &id).await?;
    if !manages {
        return Err(Error::new(
            403,
            "access_denied",
            "Only somebody who manages the connection can answer this request.",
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
    for item in &mut r.tools {
        let Some(approve) = decisions.remove(&item.tool) else {
            continue;
        };
        if item.status != "pending" {
            return Err(closed());
        }
        if approve {
            if item.tool != EVERY_TOOL
                && !con::tool_enabled(&app, &c, &r.requester_uuid, &item.tool)?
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
    if !approved.is_empty() {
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
        con::give(&app, &c, a.uuid(), grant, existing, false)?;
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
        json!({"data": view(&app, &r, &c, &a.account, r.status == "pending")}),
    ))
}
/// Withdraw a request that has not been answered yet.
pub async fn cancel(
    State(app): State<App>,
    a: Auth,
    Path(id): Path<String>,
) -> Result<Json<Value>> {
    let (r, _, _) = load(&app, &a.account, &id).await?;
    let lock = app.lock(&format!("connection:{}", r.connection_id));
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
    Ok(Json(json!({"data": view(&app, &r, &c, &a.account, false)})))
}
