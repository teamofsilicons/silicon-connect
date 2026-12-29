use crate::{
    accounts::{self, AccountRow},
    auth::{self, Auth},
    calls, confirmations,
    connections::{self as con, ConnectionRecord},
    error::{Error, Result},
    sessions::{self, Key, Open},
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
use silicon_connect_mcp::{
    Catalog, Endpoint, ExecutionOptions, McpSession, NetworkPolicy, ToolSchemas,
};
use std::{collections::BTreeMap, sync::Arc, time::Duration};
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
    sessions::close_for(app, cid);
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
/// Erase the input, progress and result of every finished call `select` picks. The
/// record and its idempotency key stay, so an erased call is never sent again.
pub fn erase_content(app: &App, select: impl Fn(&CallRecord) -> bool) -> Result<()> {
    erase_while(app, || true, select)
}
fn erase_while(
    app: &App,
    go_on: impl Fn() -> bool,
    select: impl Fn(&CallRecord) -> bool,
) -> Result<()> {
    app.store.each::<CallRecord>(Some("call"), |r| {
        if !r.erased && !r.pending() && select(&r) {
            erase(app, &r.invocation.id)?;
        }
        Ok(go_on())
    })
}
fn erase(app: &App, id: &str) -> Result<()> {
    app.store.update::<CallRecord>("call", id, |current| {
        current.params = Value::Null;
        current.progress = None;
        current.invocation.result = None;
        current.erased = true;
        true
    })?;
    Ok(())
}
/// Empty the calls of a deleted connection, and forget that this was still to be done.
pub fn forget_calls(app: &App, connection: &str) -> Result<()> {
    erase_content(app, |r| r.invocation.connection_id == connection)?;
    app.store.delete("erase", connection)
}
/// The row up to which every call is empty, for `expire_content`.
const EMPTIED: &str = "calls-emptied";
/// Erase what is older than `CONTENT_DAYS`, and what a deleted connection left behind when
/// this service stopped just then. Calls are in the order they were made, so this reads
/// only from the oldest one that still has content to the first one that is not due.
fn expire_content(app: &App) -> Result<()> {
    let oldest = now() - CONTENT_DAYS * 86_400;
    let go_on = || !app.stopping.is_cancelled();
    let due =
        |r: &CallRecord| r.invocation.completed_at.unwrap_or(r.invocation.created_at) <= oldest;
    for connection in app.store.list::<String>("erase", None)? {
        forget_calls(app, &connection)?;
    }
    let Some(mut emptied) = app.store.kept::<i64>(EMPTIED)? else {
        // The first time: an earlier version left no word of the connections it deleted.
        erase_while(app, go_on, |r| {
            due(r)
                || matches!(
                    app.store
                        .get::<Value>("connection", &r.invocation.connection_id),
                    Ok(None)
                )
        })?;
        if go_on() {
            app.store.keep(EMPTIED, &0, now() + 10 * 365 * 86_400)?;
        }
        return Ok(());
    };
    let mut all = true;
    app.store
        .oldest_first::<CallRecord>("call", emptied, |row, r| {
            if r.invocation.created_at > oldest {
                return Ok(false);
            }
            if !r.erased && !r.pending() && due(&r) {
                erase(app, &r.invocation.id)?;
            } else {
                all &= r.erased;
            }
            if all {
                emptied = row;
            }
            Ok(go_on())
        })?;
    app.store.keep(EMPTIED, &emptied, now() + 10 * 365 * 86_400)
}
/// Erase old content and sign-ins that nobody finished once an hour, in one of the copies.
pub async fn expiry_worker(app: App) {
    let mut interval = tokio::time::interval(Duration::from_secs(600));
    loop {
        tokio::select! { _ = app.stopping.cancelled() => break, _ = interval.tick() => {} }
        let worker = app.clone();
        // There can be many to erase.
        let erased =
            tokio::task::spawn_blocking(move || match worker.store.claim("erase", 3500)? {
                true => crate::oauth::sweep(&worker)
                    .and_then(|()| con::drop_unowned(&worker))
                    .and_then(|()| expire_content(&worker)),
                false => Ok(()),
            });
        if let Ok(Err(error)) = erased.await {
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
    sessions::close_for(app, uuid);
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
/// policy and provider account, as the caller that started it. Memberships are read anew.
pub async fn revalidate(app: &App, r: &CallRecord) -> Result<(Auth, ConnectionRecord)> {
    let mut a = auth::for_account(app, &r.caller_uuid, r.invocation.created_at)?;
    crate::organizations::restore(
        app,
        &mut a.account,
        r.other.get("work_session").and_then(Value::as_str),
    )
    .await?;
    let c = still_allowed(app, r, &a.account).await?;
    Ok((a, c))
}
async fn still_allowed(app: &App, r: &CallRecord, who: &AccountRow) -> Result<ConnectionRecord> {
    let tool = r.invocation.tool_name.as_deref();
    let checked = con::check(app, who, &r.invocation.connection_id, tool).await?;
    if checked.connection.version != r.connection_version {
        return Err(Error::new(
            409,
            "connection_changed",
            "The connection changed while the request was pending.",
            "Refresh connection details and start a new request.",
        ));
    }
    if !checked.permits(&r.invocation.method, tool) {
        return Err(Error::denied());
    }
    if !checked.connected {
        return Err(Error::new(
            401,
            "provider_authentication_required",
            "This execution account is not connected.",
            "Connect your provider account or ask the shared account owner to reconnect.",
        ));
    }
    Ok(checked.connection)
}
fn result_response(r: &CallRecord) -> Result<Json<Value>> {
    if let Some(e) = &r.invocation.error {
        let status = match e.code.as_str() {
            "sign_in_revoked" => StatusCode::UNAUTHORIZED,
            "accounts_unavailable" => StatusCode::SERVICE_UNAVAILABLE,
            _ => StatusCode::BAD_GATEWAY,
        };
        return Err(Error(status, e.clone()));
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
    checked: Option<ConnectionRecord>,
    sender: &Auth,
    cancellation: CancellationToken,
    answer: Map<String, Value>,
) -> Result<Value> {
    // It runs as its caller, also when somebody else's answer lets it go on.
    let (a, c) = match checked {
        Some(c) => (sender.clone(), c),
        None => revalidate(app, r).await?,
    };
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
    let account = r.execution_account_uuid.as_deref();
    let key = Key::new(&c, &r.caller_uuid, account, &endpoint, policy);
    let whole_list = r.invocation.method == "tools/list" && r.params.get("cursor").is_none();
    if whole_list
        && let Some(catalog) = app.sessions.listed(&key)
        && catalog.complete
    {
        let (actor, c) = revalidate(app, r).await?;
        let mut result = sessions::as_result(&catalog);
        listed_tools(app, &c, &actor.account, r, &mut result).await?;
        return Ok(result);
    }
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
    let _progress = tokio_util::task::AbortOnDropHandle::new(progress_task);
    let options = ExecutionOptions {
        timeout: Duration::from_millis(r.timeout_ms),
        network_policy: policy,
        cancellation,
        progress: Some(tx),
        ..Default::default()
    };
    let provider = Provider {
        app,
        r,
        sender,
        key,
        endpoint,
        options,
        answer,
    };
    let mut fresh = false;
    loop {
        let mut open = match app.sessions.take(app, &provider.key) {
            Some(open) if !fresh => open,
            other => {
                sessions::close(app, other.into_iter().map(|open| open.session).collect());
                provider.open().await?
            }
        };
        let mut sent = false;
        let remembered = app.sessions.listed(&provider.key);
        let outcome = provider
            .send(&mut open.session, remembered.clone(), &mut sent)
            .await;
        let code = outcome.as_ref().err().map(|e| e.1.code.as_str());
        let reused = open.reused;
        // Only after an answer is the session surely as it was before the call.
        match code {
            None | Some("upstream_error" | "invalid_arguments" | "tool_not_found") => {
                app.sessions.give_back(app, provider.key.clone(), open)
            }
            _ => sessions::close(app, vec![open.session]),
        }
        let wrong_tools = matches!(
            code,
            Some("upstream_error" | "invalid_arguments" | "invalid_schema" | "invalid_result")
        );
        if remembered.is_some() && wrong_tools {
            // The tools may have changed since they were listed.
            app.sessions.forget_list(&provider.key);
            if !sent {
                continue;
            }
        }
        // What was sent is only sent again when the provider said that it did not take it.
        let not_taken = match code {
            Some("session_expired") => true,
            Some("upstream_transport_error" | "dispatch_failed" | "connection_lost") => !sent,
            _ => false,
        };
        if reused && not_taken {
            fresh = true;
            continue;
        }
        return outcome;
    }
}
/// One call to a provider.
struct Provider<'a> {
    app: &'a App,
    r: &'a CallRecord,
    sender: &'a Auth,
    key: Key,
    endpoint: Endpoint,
    options: ExecutionOptions,
    answer: Map<String, Value>,
}
impl Provider<'_> {
    async fn open(&self) -> Result<Open> {
        let Endpoint::Http { url, .. } = &self.endpoint else {
            return Err(Error::internal());
        };
        let sessions = &self.app.sessions;
        let closings = sessions.closings();
        let mut options = self.options.clone();
        options.legacy_handshake = sessions.older(url);
        let mut session = McpSession::connect(&self.endpoint, &options).await;
        if options.legacy_handshake
            && (session.as_ref().err()).is_some_and(|error| error.code == "connection_failed")
        {
            // It may have been replaced by a newer server.
            options.legacy_handshake = false;
            session = McpSession::connect(&self.endpoint, &options).await;
        }
        Ok(sessions.opened(url, session?, closings))
    }
    /// `sent` says afterwards whether the request itself may have left.
    async fn send(
        &self,
        session: &mut McpSession,
        remembered: Option<Arc<Catalog>>,
        sent: &mut bool,
    ) -> Result<Value> {
        let (app, r) = (self.app, self.r);
        let mut options = self.options.clone();
        let calls_tool = r.invocation.method == "tools/call";
        // Asked while the tool is looked up: reading may rest on an answer from a moment ago,
        // anything else may not.
        let signed_in = async {
            match calls_tool {
                true => {
                    app.accounts
                        .ensure_active(self.sender.token(), self.sender.uuid(), true)
                        .await
                }
                false => Ok(()),
            }
        };
        let prepare = async {
            if !calls_tool {
                return Ok(None);
            }
            let target = r
                .invocation
                .tool_name
                .as_deref()
                .ok_or_else(|| Error::bad("A tool name is required."))?;
            if let Some(catalog) = remembered
                && let Some(schemas) = ToolSchemas::find(&catalog.tools, target)?
            {
                return Ok(Some(schemas));
            }
            let catalog = Arc::new(session.catalog(target, &options).await?);
            app.sessions.remember(&self.key, catalog.clone());
            Ok::<_, Error>(ToolSchemas::find(&catalog.tools, target)?)
        };
        let (schemas, signed_in) = tokio::join!(prepare, signed_in);
        signed_in?;
        if let Some(schemas) = schemas? {
            options.input_schema = Some(schemas.input_schema);
            options.output_schema = schemas.output_schema;
            options.confirmation = Some(self.answer.clone());
        }
        // Discovery may take time; re-check policy immediately before actual dispatch.
        let (current_actor, current_connection) = revalidate(app, r).await?;
        let request = session.request(&r.invocation.method, r.params.clone(), options);
        let mut result = match request.await {
            // These are found before anything is sent.
            Err(error) if !error.outcome_unknown => {
                *sent = !matches!(error.code.as_str(), "invalid_arguments" | "invalid_schema");
                return Err(error.into());
            }
            answer => {
                *sent = true;
                answer?
            }
        };
        if r.invocation.method == "tools/list" {
            if r.params.get("cursor").is_none()
                && let Some(catalog) = Catalog::of(&result)
                && catalog.complete
            {
                app.sessions.remember(&self.key, Arc::new(catalog));
            }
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
    a: Auth,
    Path(name): Path<String>,
    Json(input): Json<RpcInput>,
) -> Result<Json<Value>> {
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
    let checked = con::check(&app, &a.account, &name, tool.as_deref()).await?;
    let c = &checked.connection;
    if !checked.owner_active {
        return Err(Error::new(
            403,
            "connection_owner_inactive",
            "The connection's owner ended Silicon Connect access, so this connection cannot run.",
            "The owner must sign in again before anyone can use its tools.",
        ));
    }
    if let Some(approved) = &checked.approved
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
    if !checked.enabled {
        return Err(Error::new(
            403,
            "tool_disabled",
            "This tool is turned off for your account.",
            "Ask the connection's owner to turn it on.",
        ));
    }
    if !checked.connected {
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
            .then(|| con::execution_account(c, a.uuid()).to_owned()),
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
        start(&app, r.clone(), Some(c.clone()), a.clone(), Map::new());
    }
    // Whichever copy ends the call, this one hears of it.
    let left = Duration::from_secs(u64::try_from(r.expires_at + 1 - now()).unwrap_or(0));
    if !calls::over(&app, &call_id, left).await? {
        calls::update(&app, &call_id, |r| {
            if r.awaits_answer() {
                return false;
            }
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
    if current.awaits_answer() {
        return Err(confirmations::required(&app, &current));
    }
    // Whoever lost the right meanwhile does not see the answer either.
    let who = auth::for_account(&app, a.uuid(), current.invocation.created_at)?;
    let who = AccountRow {
        organization: a.account.organization,
        ..who.account
    };
    still_allowed(&app, &current, &who).await?;
    result_response(&current)
}
/// Run a cloud call in the background. `checked` is its connection when the right to use it
/// was checked just now. `answer` continues a call that waited for a confirmation, and
/// `sender` is whoever sends it this time.
pub fn start(
    app: &App,
    r: CallRecord,
    checked: Option<ConnectionRecord>,
    sender: Auth,
    answer: Map<String, Value>,
) {
    app.tasks
        .spawn(run(app.clone(), r, checked, sender, answer));
}
/// Call the provider and record what came of it, also when nobody waits any more. When
/// somebody ends the call, in this copy or another, the provider is told to stop.
async fn run(
    app: App,
    r: CallRecord,
    checked: Option<ConnectionRecord>,
    a: Auth,
    answer: Map<String, Value>,
) {
    let id = &r.invocation.id;
    let cancel = CancellationToken::new();
    let limit = Duration::from_millis(r.timeout_ms);
    let provider =
        tokio::time::timeout(limit, remote(&app, &r, checked, &a, cancel.clone(), answer));
    tokio::pin!(provider);
    let ended = async { while !matches!(calls::over(&app, id, limit).await, Ok(true)) {} };
    let output = tokio::select! {
        output = &mut provider => output,
        _ = ended => {
            cancel.cancel();
            provider.await
        }
    };
    let output = match output {
        Ok(Ok(result)) if confirmations::asks(&result) => {
            match confirmations::ask(&app, &r, &a, &result).await {
                Ok(()) => return,
                Err(error) => Ok(Err(error)),
            }
        }
        output => output,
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
    let tool = r.invocation.tool_name.as_deref();
    let checked = con::check(app, &caller, &r.invocation.connection_id, tool).await?;
    if !checked.permits(&r.invocation.method, tool) {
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
        crate::calls::save(app, &record).unwrap();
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
        erase(app, &id).unwrap();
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

        // What an earlier release left behind a deleted connection goes the first time.
        finished(app, "orphan", "Scout", &own, 0);
        app.store.take::<i64>(EMPTIED).unwrap();
        expire_content(app).unwrap();
        assert!(erased(app, "orphan") && !erased(app, "new"));

        // So does what a deleted connection left when the service stopped just then.
        let cut = connect(&f, "cut", "none").await;
        finished(app, "cut", "Scout", &cut, 0);
        app.store.delete_connection(&cut).unwrap();
        let worker = tokio::spawn(expiry_worker(app.clone()));
        tokio::time::timeout(Duration::from_secs(5), async {
            while !stored(app, "cut").erased {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
            app.stopping.cancel();
            worker.await.unwrap();
        })
        .await
        .expect("the worker erases at start and stops when told");
        assert!(erased(app, "cut") && !erased(app, "new"));

        // So does what others did through the connections of a deleted account.
        crate::accounts_webhook::delete_account_data(app, "Ada").unwrap();
        assert!(erased(app, "new"));
    }
    #[tokio::test]
    async fn old_deleted_and_disconnected_calls_lose_their_content() {
        content_is_erased(fixture().await).await;
    }
}
