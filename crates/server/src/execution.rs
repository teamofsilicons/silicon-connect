use crate::{
    accounts::{self, AccountRow},
    auth::{self, Auth, Live},
    confirmations,
    connections::{self as con, ConnectionRecord},
    error::{Error, Result},
    state::{App, hash, id, now},
    store::ENV,
};
use axum::{
    Json,
    extract::{Path, Query, State},
    http::StatusCode,
};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use silicon_connect_core::{ApiError, HostJobResult, Invocation, RpcInput, RpcOutput};
use silicon_connect_mcp::{Endpoint, ExecutionOptions, McpSession, NetworkPolicy};
use std::{collections::BTreeMap, time::Duration};
use tokio_util::sync::CancellationToken;

/// How long a finished call keeps its input and result. The privacy policy and the
/// docs name this number.
const CONTENT_DAYS: i64 = 30;

/// Stored invocation. `other` keeps fields of earlier releases verbatim.
#[derive(Clone, Default, Serialize, Deserialize)]
pub struct InvocationData {
    pub id: String,
    pub connection_id: String,
    pub connection_name: String,
    pub method: String,
    pub tool_name: Option<String>,
    pub status: String,
    pub created_at: i64,
    pub completed_at: Option<i64>,
    pub result: Option<Value>,
    pub error: Option<ApiError>,
    #[serde(flatten)]
    pub other: Map<String, Value>,
}
#[derive(Clone, Default, Serialize, Deserialize)]
pub struct CallRecord {
    pub invocation: InvocationData,
    /// The account that made the call (empty for records not yet re-keyed).
    #[serde(default)]
    pub caller_uuid: String,
    /// Whose provider account runs it; `None` without provider authentication.
    #[serde(default)]
    pub execution_account_uuid: Option<String>,
    pub host_id: Option<String>,
    pub params: Value,
    pub timeout_ms: u64,
    pub expires_at: i64,
    pub connection_version: i64,
    pub fingerprint: String,
    pub progress: Option<Value>,
    /// The input, progress and result were erased; the rest stays for Activity.
    #[serde(default)]
    pub erased: bool,
    #[serde(flatten)]
    pub other: Map<String, Value>,
}
impl CallRecord {
    pub fn pending(&self) -> bool {
        matches!(self.invocation.status.as_str(), "queued" | "running") || self.awaits_answer()
    }
    /// There was a result, and it was erased (a failed call has only its error).
    pub fn result_expired(&self) -> bool {
        self.erased && self.invocation.error.is_none()
    }
    /// The public view: identities are shown by their current ids.
    pub fn view(&self, app: &App) -> Invocation {
        let i = &self.invocation;
        Invocation {
            id: i.id.clone(),
            connection_id: i.connection_id.clone(),
            connection_name: i.connection_name.clone(),
            caller: accounts::reference(app, &self.caller_uuid),
            execution_account: self
                .execution_account_uuid
                .as_deref()
                .map(|uuid| accounts::reference(app, uuid)),
            method: i.method.clone(),
            tool_name: i.tool_name.clone(),
            status: i.status.clone(),
            created_at: i.created_at,
            completed_at: i.completed_at,
            result: i.result.clone(),
            result_expired: self.result_expired(),
            error: i.error.clone(),
        }
    }
}
pub fn save(app: &App, r: &CallRecord) -> Result<()> {
    app.store.put(
        "call",
        &r.invocation.id,
        ENV,
        &r.caller_uuid,
        &r.caller_uuid,
        None,
        r,
        None,
    )
}
pub async fn network_policy(app: &App, url: &str) -> Result<NetworkPolicy> {
    let parsed = url::Url::parse(url).map_err(|_| Error::bad("Invalid MCP URL."))?;
    if app
        .config
        .upstream_origins
        .contains(&parsed.origin().ascii_serialization())
    {
        return Ok(NetworkPolicy::LocalHost);
    }
    silicon_connect_mcp::validate_public_url(url).await?;
    Ok(NetworkPolicy::PublicInternet)
}
pub fn invalidated_error(unknown: bool) -> ApiError {
    ApiError{code:"access_changed".into(),message:"Access, account configuration or connection state changed while this request was pending.".into(),recovery:Some("Refresh access and inspect activity before repeating an action.".into()),outcome_unknown:unknown}
}
pub fn invalidate_connection(app: &App, cid: &str) -> Result<()> {
    cancel_pending(
        app,
        |r| r.invocation.connection_id == cid,
        invalidated_error,
    )
}
/// Cancel every pending call `select` picks. Running work gets an unknown outcome.
pub fn cancel_pending(
    app: &App,
    select: impl Fn(&CallRecord) -> bool,
    error: impl Fn(bool) -> ApiError,
) -> Result<()> {
    for r in app.store.list::<CallRecord>("call", None)? {
        if select(&r) && r.pending() {
            if let Some(cancel) = app
                .active
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .get(&r.invocation.id)
            {
                cancel.cancel();
            }
            app.store
                .update::<CallRecord>("call", &r.invocation.id, |current| {
                    if !current.pending() {
                        return false;
                    }
                    current.invocation.error = Some(error(current.invocation.status == "running"));
                    current.invocation.status = "cancelled".into();
                    current.invocation.completed_at = Some(now());
                    true
                })?;
        }
    }
    app.jobs.notify_waiters();
    Ok(())
}
/// Erase the input, progress and result of every finished call `select` picks. The
/// record and its idempotency key stay, so an erased call is never sent again.
pub fn erase_content(app: &App, select: impl Fn(&CallRecord) -> bool) -> Result<()> {
    for r in app.store.list::<CallRecord>("call", None)? {
        if !r.erased && !r.pending() && select(&r) {
            app.store
                .update::<CallRecord>("call", &r.invocation.id, |current| {
                    current.params = Value::Null;
                    current.progress = None;
                    current.invocation.result = None;
                    current.erased = true;
                    true
                })?;
        }
    }
    Ok(())
}
/// Erase what is older than `CONTENT_DAYS`, and what a connection that no longer
/// exists left behind (deleted by an earlier release, or just before a stop).
fn expire_content(app: &App) -> Result<()> {
    let oldest = now() - CONTENT_DAYS * 86_400;
    erase_content(app, |r| {
        r.invocation.completed_at.unwrap_or(r.invocation.created_at) <= oldest
            || matches!(
                app.store
                    .get::<Value>("connection", &r.invocation.connection_id),
                Ok(None)
            )
    })
}
pub async fn expiry_worker(app: App, shutdown: CancellationToken) {
    let mut interval = tokio::time::interval(Duration::from_secs(3600));
    loop {
        tokio::select! { _ = shutdown.cancelled() => break, _ = interval.tick() => {} }
        if let Err(error) = expire_content(&app) {
            tracing::warn!(code=%error.1.code, "Erasing old call content will retry later");
        }
    }
}
pub fn result_expired_error(id: &str) -> Error {
    Error::new(
        410,
        "result_expired",
        format!(
            "Call {id} finished, but its result was erased. Results are kept for {CONTENT_DAYS} days, and only while their connection exists and its provider account stays connected."
        ),
        &format!(
            "silicon-connect activity show {id} still shows its outcome. To read something again, make a new call with a new idempotency key; do not repeat an action that changed something."
        ),
    )
}
/// End the pending work of an account that signed out, lost access or was deleted.
pub fn cancel_account_work(app: &App, uuid: &str) -> Result<()> {
    cancel_pending(
        app,
        |r| r.caller_uuid == uuid,
        |unknown| {
            ApiError {
            code: "access_changed".into(),
            message: "The account that made this request signed out or lost access to Silicon Connect while it was pending.".into(),
            recovery: Some("Sign in again and inspect activity before repeating an action.".into()),
            outcome_unknown: unknown,
        }
        },
    )
}
/// Re-check stored work against current account state, connection access, tool
/// policy and provider account, as the caller that started it.
pub async fn revalidate(app: &App, r: &CallRecord) -> Result<(Auth, ConnectionRecord)> {
    let mut a = auth::for_account(app, &r.caller_uuid, r.invocation.created_at)?;
    crate::organizations::restore(
        app,
        &mut a.account,
        r.other.get("work_session").and_then(Value::as_str),
    )
    .await?;
    let (c, access) = con::resolve(app, &a.account, &r.invocation.connection_id, false).await?;
    if c.version != r.connection_version {
        return Err(Error::new(
            409,
            "connection_changed",
            "The connection changed while the request was pending.",
            "Refresh connection details and start a new request.",
        ));
    }
    if !con::permitted(
        app,
        &c,
        &a.account,
        access,
        &r.invocation.method,
        r.invocation.tool_name.as_deref(),
    )? {
        return Err(Error::denied());
    }
    if !con::account_status(app, &c, &a.account)?.connected {
        return Err(Error::new(
            401,
            "provider_authentication_required",
            "This execution account is not connected.",
            "Connect your provider account or ask the shared account owner to reconnect.",
        ));
    }
    Ok((a, c))
}
fn result_response(r: &CallRecord) -> Result<Json<Value>> {
    if let Some(e) = &r.invocation.error {
        return Err(Error(StatusCode::BAD_GATEWAY, e.clone()));
    }
    if let Some(result) = &r.invocation.result {
        return Ok(Json(
            json!({"data":RpcOutput{call_id:r.invocation.id.clone(),result:result.clone()}}),
        ));
    }
    if r.erased {
        return Err(result_expired_error(&r.invocation.id));
    }
    Err(Error::new(
        409,
        "operation_in_progress",
        format!(
            "Operation {} has already been accepted and is still running.",
            r.invocation.id
        ),
        &format!(
            "Use silicon-connect activity show {} to inspect its outcome; do not repeat it with another idempotency key.",
            r.invocation.id
        ),
    ))
}
async fn remote(
    app: &App,
    r: &CallRecord,
    cancellation: CancellationToken,
    answer: Map<String, Value>,
) -> Result<Value> {
    let (a, c) = revalidate(app, r).await?;
    let url = c.url.clone().ok_or_else(Error::internal)?;
    let policy = network_policy(app, &url).await?;
    let mut headers = BTreeMap::new();
    let mut bearer = None;
    if c.auth_mode != "none" {
        let g = crate::oauth::execution_grant(app, &c, &a).await?;
        if g.kind == "header" {
            headers.insert(g.header_name.ok_or_else(Error::internal)?, g.secret);
        } else {
            bearer = Some(g.secret);
        }
    }
    let endpoint = Endpoint::Http {
        url,
        headers,
        bearer_token: bearer,
    };
    let (tx, mut rx) = tokio::sync::mpsc::channel::<Value>(16);
    let progress_app = app.clone();
    let progress_id = r.invocation.id.clone();
    let progress_task = tokio::spawn(async move {
        while let Some(progress) = rx.recv().await {
            let _ = progress_app
                .store
                .update::<CallRecord>("call", &progress_id, |record| {
                    if !record.pending() {
                        return false;
                    }
                    record.progress = Some(progress);
                    true
                });
        }
    });
    let mut options = ExecutionOptions {
        timeout: Duration::from_millis(r.timeout_ms),
        network_policy: policy,
        cancellation,
        progress: Some(tx),
        ..Default::default()
    };
    let mut session = match McpSession::connect(&endpoint, &options).await {
        Ok(session) => session,
        Err(error) => {
            progress_task.abort();
            return Err(error.into());
        }
    };
    let outcome = async {
        if r.invocation.method == "tools/call" {
            let target = r
                .invocation
                .tool_name
                .as_deref()
                .ok_or_else(|| Error::bad("A tool name is required."))?;
            let schemas = session.tool_schemas(target, &options).await?;
            options.input_schema = Some(schemas.input_schema);
            options.output_schema = schemas.output_schema;
            options.confirmation = Some(answer);
        }
        // Discovery may take time; re-check policy immediately before actual dispatch.
        let (current_actor, current_connection) = revalidate(app, r).await?;
        let mut result = session
            .request(&r.invocation.method, r.params.clone(), options)
            .await?;
        if r.invocation.method == "tools/list" {
            listed_tools(
                app,
                &current_connection,
                &current_actor.account,
                r,
                &mut result,
            )
            .await?;
        }
        Ok(result)
    }
    .await;
    session.close().await;
    progress_task.abort();
    outcome
}
/// Mark which tools of a `tools/list` result the caller can use, and remember the
/// list when a manager asked for it.
pub async fn listed_tools(
    app: &App,
    c: &ConnectionRecord,
    who: &AccountRow,
    r: &CallRecord,
    result: &mut Value,
) -> Result<()> {
    let access = con::access(app, c, who).await?.ok_or_else(Error::denied)?;
    if access.manages() {
        con::remember_tools(app, c, result, r.params.get("cursor").is_none())?;
    }
    let approved = con::scope(app, c, who, access)?;
    if let Some(tools) = result.get_mut("tools").and_then(Value::as_array_mut) {
        for tool in tools {
            let name = tool.get("name").and_then(Value::as_str).unwrap_or("");
            let approved = approved.as_ref().is_none_or(|tools| tools.contains(name));
            let enabled = approved && con::tool_enabled(app, c, &who.uuid, name)?;
            if let Some(map) = tool.as_object_mut() {
                map.insert("enabled".into(), json!(enabled));
                map.insert("approved".into(), json!(approved));
            }
        }
    }
    Ok(())
}

pub async fn execute(
    State(app): State<App>,
    Live(a): Live,
    Path(name): Path<String>,
    Json(input): Json<RpcInput>,
) -> Result<Json<Value>> {
    let (c, access) = con::resolve(&app, &a.account, &name, false).await?;
    if app
        .store
        .account(&c.owner_uuid)?
        .is_some_and(|owner| !owner.active())
    {
        return Err(Error::new(
            403,
            "connection_owner_inactive",
            "The connection's owner ended Silicon Connect access, so this connection cannot run.",
            "The owner must sign in again before anyone can use its tools.",
        ));
    }
    if !matches!(
        input.method.as_str(),
        "tools/list"
            | "tools/call"
            | "resources/list"
            | "resources/templates/list"
            | "resources/read"
            | "prompts/list"
            | "prompts/get"
            | "completion/complete"
    ) {
        return Err(Error::bad(
            "This MCP method is not supported. Use tools, resources, prompts or completion.",
        ));
    }
    let params = if input.params.is_null() {
        json!({})
    } else {
        input.params
    };
    if !params.is_object() {
        return Err(Error::bad("MCP parameters must be a JSON object."));
    }
    let tool = if input.method == "tools/call" {
        Some(
            params
                .get("name")
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
                .ok_or_else(|| Error::bad("A tool name is required."))?
                .to_owned(),
        )
    } else {
        None
    };
    if let Some(approved) = con::scope(&app, &c, &a.account, access)?
        && input.method != "tools/list"
        && tool.as_ref().is_none_or(|t| !approved.contains(t))
    {
        return Err(Error::new(
            403,
            "permission_required",
            match &tool {
                Some(tool) => format!("You do not have permission to use {tool} on this connection."),
                None => "You have permission for named tools only, not for this connection's resources or prompts.".into(),
            },
            &format!(
                "Ask for it: silicon-connect request new {} --tool {} --reason \"why you need it\"",
                c.id,
                tool.as_deref().unwrap_or("'*'")
            ),
        ));
    }
    if let Some(t) = &tool
        && !con::tool_enabled(&app, &c, a.uuid(), t)?
    {
        return Err(Error::new(
            403,
            "tool_disabled",
            "This tool is turned off for your account.",
            "Ask the connection's owner to turn it on.",
        ));
    }
    if !con::account_status(&app, &c, &a.account)?.connected {
        return Err(Error::new(
            401,
            "provider_authentication_required",
            "Your execution account is not connected.",
            "Run account connect for this connection.",
        ));
    }
    // MCP health is an advisory snapshot. A slow initialization or a provider
    // accepting only one process must still be callable within the call timeout.
    // Admission depends on the actual connector registration and current account.
    if let Some(host) = &c.host_id
        && app
            .store
            .get::<crate::hosts::HostRecord>("host", host)?
            .is_none_or(|h| h.last_seen <= now() - 35 || !h.registered.contains(&c.id))
    {
        return Err(Error::new(
            503,
            "host_offline",
            "The configured MCP host is offline or has not registered this connection.",
            "Start its host daemon and keep the MCP application running.",
        ));
    }
    let fingerprint = hash(&json!([c.id, input.method, params]).to_string());
    if let Some(waiting) = confirmations::already_asked(&app, a.uuid(), &fingerprint)? {
        return Err(waiting);
    }
    let replay_key = if let Some(k) = input.idempotency_key {
        if k.is_empty() || k.len() > 255 {
            return Err(Error::bad("Idempotency key must contain 1–255 characters."));
        }
        Some(hash(&json!([a.uuid(), c.id, k]).to_string()))
    } else {
        None
    };
    let lock = app.lock(&format!("call:{}", replay_key.clone().unwrap_or_else(id)));
    let guard = lock.lock().await;
    let (current_connection, access) = con::resolve(&app, &a.account, &c.id, false).await?;
    if current_connection.version != c.version
        || !con::account_status(&app, &current_connection, &a.account)?.connected
        || !con::permitted(
            &app,
            &current_connection,
            &a.account,
            access,
            &input.method,
            tool.as_deref(),
        )?
    {
        return Err(Error::denied());
    }
    let timeout = input.timeout_ms.unwrap_or(120000).clamp(100, 600000);
    let mut r = CallRecord {
        invocation: InvocationData {
            id: String::new(),
            connection_id: c.id.clone(),
            connection_name: c.name.clone(),
            method: input.method,
            tool_name: tool,
            status: if c.host_id.is_some() {
                "queued"
            } else {
                "running"
            }
            .into(),
            created_at: now(),
            completed_at: None,
            result: None,
            error: None,
            other: Map::new(),
        },
        caller_uuid: a.uuid().into(),
        execution_account_uuid: (c.auth_mode != "none")
            .then(|| con::execution_account(&c, a.uuid()).to_owned()),
        host_id: c.host_id.clone(),
        params,
        timeout_ms: timeout,
        expires_at: now() + timeout.div_ceil(1000) as i64,
        connection_version: c.version,
        fingerprint: fingerprint.clone(),
        progress: None,
        erased: false,
        other: Map::new(),
    };
    if crate::organizations::is_group(&c.owner_uuid) {
        r.other
            .insert("work_session".into(), json!(app.work_sessions.retain(&a)));
        r.other.insert("work_group".into(), json!(&c.owner_uuid));
    }
    let (r, created) = app.store.create_public(
        "call",
        ENV,
        a.uuid(),
        a.uuid(),
        None,
        replay_key.as_deref(),
        |id| {
            r.invocation.id = id;
            r
        },
    )?;
    if !created {
        if r.fingerprint != fingerprint {
            return Err(Error::new(
                409,
                "idempotency_conflict",
                "This key was used for a different request.",
                "Use a new key only for a new operation.",
            ));
        }
        return result_response(&r);
    }
    let call_id = r.invocation.id.clone();
    drop(guard);
    if c.host_id.is_none() {
        start(&app, r.clone(), a.clone(), Map::new());
    }
    app.jobs.notify_waiters();
    loop {
        let current = app
            .store
            .get::<CallRecord>("call", &call_id)?
            .ok_or_else(Error::missing)?;
        if current.awaits_answer() {
            return Err(confirmations::required(&app, &current));
        }
        if !current.pending() {
            revalidate(&app, &current).await?;
            return result_response(&current);
        }
        if now() > current.expires_at {
            let unknown = current.invocation.status == "running";
            let error = ApiError {
                code: "timeout".into(),
                message: if unknown {
                    "The operation timed out after dispatch. Its outcome is unknown."
                } else {
                    "The local host did not accept the request before its deadline."
                }
                .into(),
                recovery: Some(
                    "Inspect activity and the upstream provider before trying another call.".into(),
                ),
                outcome_unknown: unknown,
            };
            finish(
                &app,
                &call_id,
                HostJobResult {
                    result: None,
                    error: Some(error),
                },
            )
            .await?;
        }
        tokio::select! {_=app.jobs.notified()=>{},_=tokio::time::sleep(Duration::from_millis(150))=>{}}
    }
}
/// Run a cloud call in the background. `answer` continues one that waited for a
/// confirmation; `a` is whoever sends it this time.
pub fn start(app: &App, task: CallRecord, a: Auth, answer: Map<String, Value>) {
    let cancel = CancellationToken::new();
    app.active
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .insert(task.invocation.id.clone(), cancel.clone());
    let app = app.clone();
    tokio::spawn(async move {
        let output = tokio::time::timeout(
            Duration::from_millis(task.timeout_ms),
            remote(&app, &task, cancel.clone(), answer),
        )
        .await;
        let output = match output {
            Ok(Ok(v)) if confirmations::asks(&v) => {
                confirmations::ask(&app, &task, &a, &v).await.map(|()| None)
            }
            Ok(output) => output.map(Some),
            Err(_) => {
                cancel.cancel();
                let mut error = Error::new(
                    504,
                    "timeout",
                    "The MCP request timed out; its outcome may be unknown.",
                    "Inspect the provider before repeating an action.",
                );
                error.1.outcome_unknown = true;
                Err(error)
            }
        };
        let result = match output {
            Ok(None) => None,
            Ok(result) => Some(HostJobResult {
                result,
                error: None,
            }),
            Err(e) => Some(HostJobResult {
                result: None,
                error: Some(e.1),
            }),
        };
        if let Some(result) = result {
            let _ = finish(&app, &task.invocation.id, result).await;
        }
        app.active
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&task.invocation.id);
    });
}
pub async fn finish(app: &App, id: &str, result: HostJobResult) -> Result<()> {
    let lock = app.lock(&format!("call:{id}"));
    let _guard = lock.lock().await;
    if result.result.is_some() == result.error.is_some() {
        return Err(Error::bad("Return exactly one of result or error."));
    }
    app.store.update::<CallRecord>("call", id, |r| {
        if !r.pending() {
            return false;
        }
        r.invocation.status = if result.error.as_ref().is_some_and(|e| e.outcome_unknown) {
            "unknown"
        } else if result.error.is_some() {
            "failed"
        } else if result.result.as_ref().and_then(|v| v.get("isError")) == Some(&Value::Bool(true))
        {
            "tool_error"
        } else {
            "completed"
        }
        .into();
        r.invocation.result = result.result;
        r.invocation.error = result.error;
        r.invocation.completed_at = Some(now());
        true
    })?;
    app.jobs.notify_waiters();
    Ok(())
}
#[derive(Deserialize)]
pub struct CallQuery {
    connection_id: Option<String>,
}
/// Accounts whose activity `who` may see: itself and the Silicons it looks after.
async fn activity_accounts(app: &App, who: &AccountRow) -> Result<Vec<String>> {
    let mut visible = vec![who.uuid.clone()];
    for silicon in app.store.silicons_of(&who.uuid)? {
        if accounts::looks_after(app, who, &silicon).await {
            visible.push(silicon.uuid);
        }
    }
    Ok(visible)
}
pub async fn list(
    State(app): State<App>,
    a: Auth,
    Query(query): Query<CallQuery>,
) -> Result<Json<Value>> {
    let cid = match query.connection_id {
        Some(n) => Some(con::resolve(&app, &a.account, &n, false).await?.0.id),
        None => None,
    };
    let visible = activity_accounts(&app, &a.account).await?;
    let out = app
        .store
        .list::<CallRecord>("call", None)?
        .into_iter()
        .filter(|r| {
            !r.caller_uuid.is_empty()
                && visible.contains(&r.caller_uuid)
                && work_result_visible(&a.account, r)
                && cid
                    .as_ref()
                    .is_none_or(|id| id == &r.invocation.connection_id)
        })
        .take(200)
        .map(|mut r| {
            r.invocation.result = None;
            r.view(&app)
        })
        .collect::<Vec<_>>();
    Ok(Json(json!({"data":out})))
}
fn work_result_visible(who: &AccountRow, r: &CallRecord) -> bool {
    r.other
        .get("work_group")
        .and_then(Value::as_str)
        .is_none_or(|group| {
            r.caller_uuid == who.uuid
                && who
                    .organization
                    .as_ref()
                    .is_some_and(|ctx| ctx.belongs(group))
        })
}
/// A call `who` made, or one made by a Silicon `who` looks after. Others answer 404.
pub async fn owned(app: &App, who: &AccountRow, id: &str) -> Result<CallRecord> {
    let r = app
        .store
        .get::<CallRecord>("call", id)?
        .ok_or_else(Error::missing)?;
    if r.caller_uuid.is_empty() || !work_result_visible(who, &r) {
        return Err(Error::missing());
    }
    if r.caller_uuid == who.uuid {
        return Ok(r);
    }
    match app.store.account(&r.caller_uuid)? {
        Some(caller) if accounts::looks_after(app, who, &caller).await => Ok(r),
        _ => Err(Error::missing()),
    }
}
/// The caller of `r` must still be able to use its connection and tool: revoked
/// access also hides old results (from the caller and its custodian alike).
pub async fn readable(app: &App, r: &CallRecord, viewer: &AccountRow) -> Result<()> {
    let mut caller = app
        .store
        .account(&r.caller_uuid)?
        .filter(|caller| caller.active())
        .ok_or_else(Error::missing)?;
    if caller.uuid == viewer.uuid {
        caller.organization = viewer.organization.clone();
    }
    let (connection, access) =
        con::resolve(app, &caller, &r.invocation.connection_id, false).await?;
    if !con::permitted(
        app,
        &connection,
        &caller,
        access,
        &r.invocation.method,
        r.invocation.tool_name.as_deref(),
    )? {
        return Err(Error::denied());
    }
    Ok(())
}
pub async fn get(State(app): State<App>, a: Auth, Path(id): Path<String>) -> Result<Json<Value>> {
    let r = owned(&app, &a.account, &id).await?;
    // An erased call shows only what Activity lists, also after its connection is gone.
    if !r.erased {
        readable(&app, &r, &a.account).await?;
    }
    let mut value = serde_json::to_value(r.view(&app))?;
    value["progress"] = r.progress.unwrap_or(Value::Null);
    Ok(Json(json!({"data":value})))
}
pub async fn cancel(
    State(app): State<App>,
    a: Auth,
    Path(id): Path<String>,
) -> Result<Json<Value>> {
    let lock = app.lock(&format!("call:{id}"));
    let _guard = lock.lock().await;
    owned(&app, &a.account, &id).await?;
    if let Some(c) = app
        .active
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get(&id)
    {
        c.cancel()
    }
    let r = app
        .store
        .update::<CallRecord>("call", &id, |r| {
            if !r.pending() {
                return false;
            }
            let unknown = r.invocation.status == "running";
            r.invocation.status = "cancelled".into();
            r.invocation.completed_at = Some(now());
            r.invocation.error = Some(ApiError {
                code: "cancelled".into(),
                message: "Cancellation requested. Completed actions cannot be undone.".into(),
                recovery: Some("Inspect the provider if dispatch had already started.".into()),
                outcome_unknown: unknown,
            });
            true
        })?
        .ok_or_else(Error::missing)?;
    app.jobs.notify_waiters();
    let mut invocation = r.view(&app);
    invocation.result = None;
    Ok(Json(json!({"data":invocation})))
}
pub fn recover(app: &App) -> Result<()> {
    for mut r in app.store.list::<CallRecord>("call", None)? {
        // A call that waits for a confirmation goes on waiting, unless it needs a sign-in
        // that was only in memory.
        if r.awaits_answer() && !r.other.contains_key("work_session") {
            continue;
        }
        if r.pending() {
            let unknown = r.invocation.status == "running";
            r.invocation.status = if unknown { "unknown" } else { "failed" }.into();
            r.invocation.completed_at = Some(now());
            r.invocation.error=Some(ApiError{code:"service_restarted".into(),message:"The service restarted before recording a final outcome. This operation was not replayed.".into(),recovery:Some("Inspect the provider before starting another operation.".into()),outcome_unknown:unknown});
            save(app, &r)?;
        }
    }
    Ok(())
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use crate::test_support::{Fixture, connection, fixture};

    const DAY: i64 = 86_400;

    /// A call by `caller` that finished `age` seconds ago, stored directly.
    fn finished(app: &App, id: &str, caller: &str, connection: &str, age: i64) {
        let record = CallRecord {
            invocation: InvocationData {
                id: id.into(),
                connection_id: connection.into(),
                connection_name: "mail".into(),
                method: "tools/call".into(),
                tool_name: Some("read".into()),
                status: "completed".into(),
                created_at: now() - age,
                completed_at: Some(now() - age),
                result: Some(json!({"content":[{"type":"text","text":"private mail"}]})),
                ..Default::default()
            },
            caller_uuid: caller.into(),
            execution_account_uuid: Some(caller.into()),
            params: json!({"name":"read","arguments":{"query":"private search"}}),
            progress: Some(json!({"message":"private progress"})),
            ..Default::default()
        };
        save(app, &record).unwrap();
    }
    fn stored(app: &App, id: &str) -> CallRecord {
        app.store.get("call", id).unwrap().unwrap()
    }
    /// Nothing private is left in the record, and Activity still has the rest.
    fn erased(app: &App, id: &str) -> bool {
        let record = stored(app, id);
        let private = serde_json::to_string(&record).unwrap().contains("private");
        assert_eq!(record.erased, !private, "{id}");
        assert_eq!(record.invocation.tool_name.as_deref(), Some("read"));
        assert_eq!(record.invocation.connection_name, "mail");
        record.erased
    }
    async fn connect(f: &Fixture, name: &str, auth_mode: &str) -> String {
        let (status, body) = f
            .as_(
                "Ada",
                "POST",
                "/api/v1/connections",
                Some(connection(name, auth_mode, "circle")),
            )
            .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        body["data"]["id"].as_str().unwrap().to_owned()
    }

    /// Also run against PostgreSQL, by `postgres_runtime_contract`.
    pub async fn content_is_erased(f: Fixture) {
        f.carbon("Ada", "c:ada");
        f.silicon("Scout", "si:scout", "Ada");
        f.carbon("Cy", "c:cy");
        f.auth("Scout").await;
        let app = &f.app;

        // Age: only finished calls past the limit lose their content.
        let open = connect(&f, "open", "none").await;
        finished(app, "old", "Scout", &open, CONTENT_DAYS * DAY);
        finished(app, "new", "Scout", &open, CONTENT_DAYS * DAY - 60);
        finished(app, "failed", "Scout", &open, CONTENT_DAYS * DAY);
        finished(app, "waiting", "Scout", &open, CONTENT_DAYS * DAY);
        let change = |id: &str, change: fn(&mut CallRecord)| {
            app.store
                .update::<CallRecord>("call", id, |r| {
                    change(r);
                    true
                })
                .unwrap();
        };
        change("failed", |r| {
            r.invocation.status = "failed".into();
            r.invocation.result = None;
            r.invocation.error = Some(Error::internal().1);
        });
        change("waiting", |r| r.invocation.status = "queued".into());
        expire_content(app).unwrap();
        assert!(erased(app, "old") && erased(app, "failed"));
        assert!(!erased(app, "new") && !erased(app, "waiting"));
        for who in ["Scout", "Ada"] {
            let (status, body) = f.as_(who, "GET", "/api/v1/calls/old", None).await;
            assert_eq!(status, StatusCode::OK, "{body}");
            let data = &body["data"];
            assert_eq!(data["result_expired"], true, "{who}: {body}");
            assert_eq!(
                (&data["result"], &data["progress"]),
                (&json!(null), &json!(null))
            );
            assert_eq!(data["status"], "completed");
        }
        let (_, body) = f.as_("Scout", "GET", "/api/v1/calls/failed", None).await;
        assert_eq!(body["data"]["result_expired"], false, "it never had one");
        assert_eq!(body["data"]["error"]["code"], "internal_error");
        let (_, body) = f.as_("Scout", "GET", "/api/v1/calls/new", None).await;
        assert_eq!(body["data"]["result_expired"], false);
        assert!(body["data"]["result"].is_object());
        assert_eq!(
            f.as_("Cy", "GET", "/api/v1/calls/old", None).await.0,
            StatusCode::NOT_FOUND
        );
        for (method, path) in [
            ("GET", "/api/v1/calls/old/assets"),
            ("GET", "/api/v1/calls/old/assets/0"),
            ("POST", "/api/v1/calls/old/assets/0/ticket"),
        ] {
            let (status, body) = f.as_("Scout", method, path, None).await;
            assert_eq!(status, StatusCode::GONE, "{path}: {body}");
            assert_eq!(body["error"]["code"], "result_expired");
        }

        // An erased call still answers its idempotency key instead of running again.
        let path = format!("/api/v1/connections/{open}/mcp");
        let request = json!({"method":"tools/call","params":{"name":"read"},"idempotency_key":"k"});
        f.as_("Scout", "POST", &path, Some(request.clone())).await;
        let calls = || app.store.list::<CallRecord>("call", None).unwrap();
        let (id, count) = (calls()[0].invocation.id.clone(), calls().len());
        change(&id, |r| {
            r.invocation.error = None;
            r.invocation.result = Some(json!({"content":[]}));
            r.invocation.completed_at = Some(0);
        });
        expire_content(app).unwrap();
        let (status, body) = f.as_("Scout", "POST", &path, Some(request)).await;
        assert_eq!(status, StatusCode::GONE, "{body}");
        assert_eq!(body["error"]["code"], "result_expired");
        assert_eq!(calls().len(), count);

        // Disconnecting erases what ran through that account, and nothing else.
        let secret = json!({"kind":"bearer","secret":"provider-token"});
        let own = connect(&f, "own", "per-user").await;
        let account = format!("/api/v1/connections/{own}/account");
        for who in ["Ada", "Scout"] {
            f.as_(who, "POST", &account, Some(secret.clone())).await;
        }
        finished(app, "adas", "Ada", &own, 0);
        finished(app, "scouts", "Scout", &own, 0);
        let (status, body) = f.as_("Ada", "DELETE", &account, None).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert!(erased(app, "adas"));
        assert!(!erased(app, "scouts") && !erased(app, "new"));

        // Behind a shared account that is every caller's content: the Silicon's
        // calls read Ada's mailbox.
        let shared = connect(&f, "shared", "shared").await;
        let account = format!("/api/v1/connections/{shared}/account");
        f.as_("Ada", "POST", &account, Some(secret)).await;
        finished(app, "read", "Scout", &shared, 0);
        change("read", |r| r.execution_account_uuid = Some("Ada".into()));
        f.as_("Ada", "DELETE", &account, None).await;
        assert!(erased(app, "read"));

        // Deleting the connection erases its calls; their caller still sees them.
        let gone = format!("/api/v1/connections/{own}");
        assert_eq!(f.as_("Ada", "DELETE", &gone, None).await.0, StatusCode::OK);
        assert!(erased(app, "scouts") && !erased(app, "new"));
        let (status, body) = f.as_("Scout", "GET", "/api/v1/calls/scouts", None).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(body["data"]["result_expired"], true);

        // What an earlier release left behind a deleted connection goes too.
        finished(app, "orphan", "Scout", &own, 0);
        let stop = CancellationToken::new();
        let worker = tokio::spawn(expiry_worker(app.clone(), stop.clone()));
        tokio::time::timeout(Duration::from_secs(5), async {
            while !stored(app, "orphan").erased {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
            stop.cancel();
            worker.await.unwrap();
        })
        .await
        .expect("the worker erases at start and stops when told");
        assert!(erased(app, "orphan") && !erased(app, "new"));

        // So does what others did through the connections of a deleted account.
        crate::accounts_webhook::delete_account_data(app, "Ada").unwrap();
        assert!(erased(app, "new"));
    }
    #[tokio::test]
    async fn old_deleted_and_disconnected_calls_lose_their_content() {
        content_is_erased(fixture().await).await;
    }
}
