use crate::{
    accounts::{self, AccountRow},
    auth::{self, Auth, Live},
    calls,
    connections::{self as con, ConnectionRecord},
    error::{Error, Result},
    state::{App, hash, now},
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
    #[serde(flatten)]
    pub other: Map<String, Value>,
}
impl CallRecord {
    pub fn pending(&self) -> bool {
        matches!(self.invocation.status.as_str(), "queued" | "running")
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
            error: i.error.clone(),
        }
    }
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
/// Check an address that somebody entered. One that is not allowed is their mistake, and
/// not a failure of the service behind it.
pub async fn check_address(app: &App, url: &str) -> Result<()> {
    match network_policy(app, url).await {
        Err(error) if error.1.code == "unsafe_endpoint" => {
            Err(Error(StatusCode::BAD_REQUEST, error.1))
        }
        checked => checked.map(|_| ()),
    }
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
/// Cancel every pending call `select` picks, whichever copy runs it. Running work gets an
/// unknown outcome.
pub fn cancel_pending(
    app: &App,
    select: impl Fn(&CallRecord) -> bool,
    error: impl Fn(bool) -> ApiError,
) -> Result<()> {
    for r in calls::pending(app, None)? {
        if select(&r) {
            calls::update(app, &r.invocation.id, |current| {
                current.invocation.error = Some(error(current.invocation.status == "running"));
                current.invocation.status = "cancelled".into();
                current.invocation.completed_at = Some(now());
                true
            })?;
        }
    }
    Ok(())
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
async fn remote(app: &App, r: &CallRecord, cancellation: CancellationToken) -> Result<Value> {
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
            let _ = calls::update(&progress_app, &progress_id, |record| {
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
    let replay_key = if let Some(k) = input.idempotency_key {
        if k.is_empty() || k.len() > 255 {
            return Err(Error::bad("Idempotency key must contain 1–255 characters."));
        }
        Some(hash(&json!([a.uuid(), c.id, k]).to_string()))
    } else {
        None
    };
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
        other: Map::new(),
    };
    if crate::organizations::is_group(&c.owner_uuid) {
        r.other.insert(
            "work_session".into(),
            json!(crate::organizations::retain(&app, &a)?),
        );
        r.other.insert("work_group".into(), json!(&c.owner_uuid));
    }
    let (r, created) = calls::create(&app, a.uuid(), replay_key.as_deref(), |id| {
        r.invocation.id = id;
        r
    })?;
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
    if c.host_id.is_none() {
        app.tasks.spawn(run(app.clone(), r.clone()));
    }
    // Whichever copy ends the call, this one hears of it.
    let left = Duration::from_secs(u64::try_from(r.expires_at + 1 - now()).unwrap_or(0));
    if !calls::over(&app, &call_id, left).await? {
        calls::update(&app, &call_id, |r| {
            let unknown = r.invocation.status == "running";
            r.invocation.status = if unknown { "unknown" } else { "failed" }.into();
            r.invocation.completed_at = Some(now());
            r.invocation.error = Some(ApiError {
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
            });
            true
        })?;
    }
    let current = app
        .store
        .get::<CallRecord>("call", &call_id)?
        .ok_or_else(Error::missing)?;
    revalidate(&app, &current).await?;
    result_response(&current)
}
/// Call the provider and record what came of it, also when nobody waits any more. When
/// somebody ends the call, in this copy or another, the provider is told to stop.
async fn run(app: App, r: CallRecord) {
    let id = &r.invocation.id;
    let cancel = CancellationToken::new();
    let limit = Duration::from_millis(r.timeout_ms);
    let provider = tokio::time::timeout(limit, remote(&app, &r, cancel.clone()));
    tokio::pin!(provider);
    let ended = async { while !matches!(calls::over(&app, id, limit).await, Ok(true)) {} };
    let output = tokio::select! {
        output = &mut provider => output,
        _ = ended => {
            cancel.cancel();
            provider.await
        }
    };
    let result = match output {
        Ok(Ok(result)) => HostJobResult {
            result: Some(result),
            error: None,
        },
        Ok(Err(error)) => HostJobResult {
            result: None,
            error: Some(error.1),
        },
        Err(_) => {
            cancel.cancel();
            let mut error = Error::new(
                504,
                "timeout",
                "The MCP request timed out; its outcome may be unknown.",
                "Inspect the provider before repeating an action.",
            );
            error.1.outcome_unknown = true;
            HostJobResult {
                result: None,
                error: Some(error.1),
            }
        }
    };
    // The provider has answered: a database that is away for a moment must not lose it.
    for pause in [1, 2, 4, 8, 0] {
        match finish(&app, id, result.clone()) {
            Ok(()) => return,
            Err(_) => tokio::time::sleep(Duration::from_secs(pause)).await,
        }
    }
    tracing::error!("The result of a call could not be saved");
}
pub fn finish(app: &App, id: &str, result: HostJobResult) -> Result<()> {
    if result.result.is_some() == result.error.is_some() {
        return Err(Error::bad("Return exactly one of result or error."));
    }
    calls::update(app, id, |r| {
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
    // A few at a time: results can be large, and nobody needs more than the newest.
    let mut out = Vec::new();
    app.store.each::<CallRecord>(Some("call"), |mut r| {
        if !r.caller_uuid.is_empty()
            && visible.contains(&r.caller_uuid)
            && work_result_visible(&a.account, &r)
            && cid
                .as_ref()
                .is_none_or(|id| id == &r.invocation.connection_id)
        {
            r.invocation.result = None;
            out.push(r.view(&app));
        }
        Ok(out.len() < 200)
    })?;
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
    readable(&app, &r, &a.account).await?;
    let mut value = serde_json::to_value(r.view(&app))?;
    value["progress"] = r.progress.unwrap_or(Value::Null);
    Ok(Json(json!({"data":value})))
}
pub async fn cancel(
    State(app): State<App>,
    a: Auth,
    Path(id): Path<String>,
) -> Result<Json<Value>> {
    owned(&app, &a.account, &id).await?;
    let r = calls::update(&app, &id, |r| {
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
    let mut invocation = r.view(&app);
    invocation.result = None;
    Ok(Json(json!({"data":invocation})))
}
