//! Confirmation prompts: a provider may ask a person before it runs a tool (MCP form
//! elicitation, as Google Workspace does). The tool has not run then. The call waits
//! while the Carbon behind the provider account answers on the website; a yes sends the
//! same call once more with the chosen answer, and anything else sends nothing.
//!
//! A Silicon can never answer, not even for itself. Neither can a program that uses a
//! Carbon's command-line sign-in: the answer must come through the website's server. The
//! provider's `requestState` never leaves this service, and `silicon-connect-mcp` refuses
//! one in a call's parameters.
use crate::{
    accounts::{self, AccountRow},
    auth::{Auth, Live},
    calls,
    connections::{self as con, Access, ConnectionRecord},
    error::{Error, Result},
    execution::{self, CallRecord},
    organizations::{self, is_group},
    requests,
    state::{App, id, now},
    ting::{self, Notice},
};
use axum::{
    Json,
    extract::{Path, State},
};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

/// The status of a call that waits for an answer. Nothing has happened at the provider.
const AWAITING: &str = "awaiting_confirmation";
const DAY: i64 = 86_400;

impl CallRecord {
    pub fn awaits_answer(&self) -> bool {
        self.invocation.status == AWAITING
    }
}

#[derive(Clone, Serialize, Deserialize)]
struct Choice {
    value: String,
    label: String,
    /// `no`, `once`, or `always` when the provider will remember it.
    effect: String,
}
/// What the provider asked about one call; stored under the call's ID.
#[derive(Clone, Serialize, Deserialize)]
struct Question {
    id: String,
    caller_uuid: String,
    fingerprint: String,
    /// Whose provider account the call uses: an account, a team or an organization.
    account: String,
    /// Who was told about it.
    asked: Vec<String>,
    created_at: i64,
    expires_at: i64,
    notification_id: String,
    /// Empty once it is closed, like the message and the choices.
    title: String,
    message: String,
    choices: Vec<Choice>,
    /// The prompt's name, the field that holds the answer, and the provider's own state.
    prompt: String,
    field: Option<String>,
    request_state: Option<String>,
    #[serde(default)]
    answered_by: Option<String>,
    #[serde(default)]
    answer: Option<String>,
    /// The caller was told how it ended.
    #[serde(default)]
    told: bool,
}
impl Question {
    /// Forget the provider's text; who answered what stays until the page is dropped.
    fn close(&mut self) {
        self.title.clear();
        self.message.clear();
        self.choices.clear();
        self.request_state = None;
    }
    fn url(&self, app: &App) -> String {
        format!("{}/confirmations/{}", app.config.web_url, self.id)
    }
    /// What the call sends along to continue with `choice`.
    fn continuation(&self, choice: &Choice) -> Map<String, Value> {
        let content = match &self.field {
            Some(field) => json!({field: choice.value}),
            None => json!({}),
        };
        let mut out = Map::new();
        out.insert(
            "inputResponses".into(),
            json!({&self.prompt: {"action":"accept","content":content}}),
        );
        if let Some(state) = &self.request_state {
            out.insert("requestState".into(), json!(state));
        }
        out
    }
}

pub fn asks(result: &Value) -> bool {
    result.get("resultType").and_then(Value::as_str) == Some("input_required")
}
struct Form {
    prompt: String,
    field: Option<String>,
    title: String,
    message: String,
    choices: Vec<Choice>,
}
/// A prompt the page can show: one form with a single choice, or with nothing to fill in.
fn form(result: &Value) -> Option<Form> {
    let prompts = result.get("inputRequests")?.as_object()?;
    let (prompt, request) = prompts.iter().next().filter(|_| prompts.len() == 1)?;
    let params = request.get("params")?;
    if request.get("method")? != "elicitation/create"
        || params.get("mode").is_some_and(|mode| mode != "form")
    {
        return None;
    }
    let text = |value: Option<&Value>| value.and_then(Value::as_str).map(str::to_owned);
    let choice = |value: String, label: Option<String>| Choice {
        effect: if value.starts_with("DENY") {
            "no"
        } else if value.starts_with("ALLOW") && value.ends_with("ALWAYS") {
            "always"
        } else {
            "once"
        }
        .into(),
        label: label.unwrap_or_else(|| value.clone()),
        value,
    };
    let fields = params
        .pointer("/requestedSchema/properties")
        .and_then(Value::as_object);
    let mut title = None;
    let mut field = None;
    let mut choices = match fields.map_or(0, Map::len) {
        0 => vec![choice("accept".into(), Some("Allow".into()))],
        1 => {
            let (name, schema) = fields?.iter().next()?;
            field = Some(name.clone());
            title = text(schema.get("title"));
            if let Some(values) = schema.get("enum").and_then(Value::as_array) {
                let labels = schema.get("enumNames");
                values
                    .iter()
                    .enumerate()
                    .map(|(i, value)| {
                        let label = text(labels.and_then(|labels| labels.get(i)));
                        Some(choice(value.as_str()?.into(), label))
                    })
                    .collect::<Option<Vec<_>>>()?
            } else {
                schema
                    .get("oneOf")?
                    .as_array()?
                    .iter()
                    .map(|option| {
                        Some(choice(
                            text(option.get("const"))?,
                            text(option.get("title")),
                        ))
                    })
                    .collect::<Option<Vec<_>>>()?
            }
        }
        _ => return None,
    };
    if choices.is_empty() {
        return None;
    }
    if !choices.iter().any(|c| c.effect == "no") {
        choices.push(Choice {
            value: String::new(),
            label: "Don't allow".into(),
            effect: "no".into(),
        });
    }
    Some(Form {
        prompt: prompt.clone(),
        field,
        title: title.unwrap_or_else(|| "Allow this?".into()),
        message: text(params.get("message")).unwrap_or_default(),
        choices,
    })
}
/// Changes to one question take turns under this name.
fn lock_name(id: &str) -> String {
    format!("confirmation:{id}")
}
/// Keep the provider's question, tell whoever can answer it, and let the call wait.
/// `a` is whoever sent the call this time: its caller, or who answered before.
pub async fn ask(app: &App, r: &CallRecord, a: &Auth, result: &Value) -> Result<()> {
    let form = form(result).ok_or_else(|| {
        Error::new(
            502,
            "unsupported_client_capability",
            "The service behind this connection asks for input that Silicon Connect cannot show to anybody, so the tool did not run.",
            "Use a client that supports this service's prompts. Do not repeat the call here.",
        )
    })?;
    let _guard = app.lock(&lock_name(&r.invocation.id)).await?;
    // The owner of the account that is used answers. Where work uses none, its admins do.
    let account = (r.execution_account_uuid.as_deref())
        .or_else(|| r.other.get("work_group").and_then(Value::as_str))
        .unwrap_or(&r.caller_uuid);
    let asked = if is_group(account) {
        requests::admins(app, a, account).await
    } else {
        vec![requests::custodian(app, account)?.unwrap_or_else(|| account.to_owned())]
    };
    let mut expires_at = now() + DAY;
    // A team's or organization's connection needs the caller's own sign-in to continue.
    if let Some(session) = r.other.get("work_session").and_then(Value::as_str) {
        expires_at = expires_at.min(organizations::session_ends(app, session)?);
    }
    let question = Question {
        id: r.invocation.id.clone(),
        caller_uuid: r.caller_uuid.clone(),
        fingerprint: r.fingerprint.clone(),
        account: account.to_owned(),
        asked,
        created_at: now(),
        expires_at,
        notification_id: id(),
        title: form.title,
        message: form.message,
        choices: form.choices,
        prompt: form.prompt,
        field: form.field,
        request_state: result
            .get("requestState")
            .and_then(Value::as_str)
            .map(str::to_owned),
        answered_by: None,
        answer: None,
        told: false,
    };
    // Whoever made the call themselves is looking at its answer already.
    let recipients: Vec<_> = (question.asked.iter())
        .filter(|uuid| **uuid != r.caller_uuid)
        .cloned()
        .collect();
    let caller = accounts::reference(app, &r.caller_uuid).id;
    let mut notice = notice(
        app,
        &question,
        r,
        "confirmationRequested",
        &r.caller_uuid,
        &caller,
        "The service wants your confirmation first. Nothing happens until you answer.",
    );
    notice.data["status"] = json!(AWAITING);
    app.store.transaction(|tx| {
        let (key, owner) = (&question.id, &question.caller_uuid);
        let value = serde_json::to_value(&question)?;
        if !tx.insert("confirmation", key, owner, owner, &value)? {
            tx.replace("confirmation", key, owner, &value)?;
        }
        let batch = &question.notification_id;
        notice.queue(app, tx, "confirmation", key, batch, &recipients)
    })?;
    calls::update(app, &r.invocation.id, |call| {
        let running = call.invocation.status == "running";
        if running {
            call.invocation.status = AWAITING.into();
        }
        running
    })?;
    ting::ensure(app, a.clone());
    Ok(())
}
fn notice<'a>(
    app: &App,
    q: &Question,
    call: &CallRecord,
    event: &'a str,
    sender: &'a str,
    account: &str,
    message: &str,
) -> Notice<'a> {
    Notice {
        event,
        sender,
        data: json!({
            "resource_id": q.id,
            "name": call.invocation.connection_name,
            "url": q.url(app),
            "account": account,
            "tools": call.invocation.tool_name.iter().collect::<Vec<_>>(),
            "message": message,
            "status": call.invocation.status,
        }),
    }
}
/// What the caller of a waiting call is told.
pub fn required(app: &App, call: &CallRecord) -> Error {
    let i = &call.invocation;
    let Ok(Some(q)) = app.store.get::<Question>("confirmation", &i.id) else {
        return Error::internal();
    };
    let who = match q.asked.as_slice() {
        [one] if *one == call.caller_uuid => "You".into(),
        [one] => accounts::reference(app, one).id,
        _ => "An admin of the team or organization that owns it".into(),
    };
    let minutes = ((q.expires_at - now()) / 60).max(1);
    let left = if minutes > 120 {
        format!("{} hours", (minutes + 30) / 60)
    } else {
        format!("{minutes} minutes")
    };
    Error::new(
        409,
        "confirmation_required",
        format!(
            "The service behind {} asks for a confirmation before it runs {}. Nothing has happened yet. {who} can answer on this page within {left}: {}",
            i.connection_name,
            i.tool_name.as_deref().unwrap_or("this tool"),
            q.url(app),
        ),
        &format!(
            "Do not repeat the call or try another way. It continues by itself after a yes. See how it ended: silicon-connect activity show {}",
            i.id
        ),
    )
}
/// The open question about the same call of the same caller: nobody is asked twice.
pub fn already_asked(app: &App, caller: &str, fingerprint: &str) -> Result<Option<Error>> {
    for q in app.store.list::<Question>("confirmation", None)? {
        if q.caller_uuid == caller
            && q.fingerprint == fingerprint
            && q.expires_at > now()
            && let Some(call) = app.store.get::<CallRecord>("call", &q.id)?
            && call.awaits_answer()
        {
            return Ok(Some(required(app, &call)));
        }
    }
    Ok(None)
}

/// The call and connection of `q` when `who` can answer it.
async fn answerable(
    app: &App,
    who: &AccountRow,
    q: &Question,
) -> Result<Option<(CallRecord, ConnectionRecord)>> {
    let Some(call) = app.store.get::<CallRecord>("call", &q.id)? else {
        return Ok(None);
    };
    let connection = &call.invocation.connection_id;
    let Some(c) = app
        .store
        .get::<ConnectionRecord>("connection", connection)?
    else {
        return Ok(None);
    };
    let answers = !who.is_silicon()
        && if is_group(&q.account) {
            con::access(app, &c, who).await?.is_some_and(Access::owns)
        } else {
            requests::answers_for(app, who, &q.account).await?
        };
    Ok(answers.then_some((call, c)))
}
async fn load(
    app: &App,
    who: &AccountRow,
    id: &str,
) -> Result<(Question, CallRecord, ConnectionRecord)> {
    if who.is_silicon() {
        return Err(Error::new(
            403,
            "carbon_required",
            "Only a Carbon can see and answer a confirmation. A Silicon cannot, not even for its own call.",
            "Give your custodian the page and wait for the answer. Do not try another way.",
        ));
    }
    if let Some(q) = app.store.get::<Question>("confirmation", id)?
        && let Some((call, c)) = answerable(app, who, &q).await?
    {
        return Ok((q, call, c));
    }
    Err(Error::new(
        404,
        "not_found",
        "There is no such question for you. It closed more than a day ago, or somebody else answers it.",
        "See Activity for how the call ended.",
    ))
}
fn view(
    app: &App,
    who: &AccountRow,
    q: &Question,
    call: &CallRecord,
    c: &ConnectionRecord,
) -> Value {
    let open = call.awaits_answer() && q.expires_at > now();
    let account = |uuid: &str| accounts::reference(app, uuid);
    json!({
        "id": q.id,
        "url": q.url(app),
        "open": open,
        "status": call.invocation.status,
        "error": call.invocation.error,
        "connection_id": c.id,
        "connection_name": c.name,
        "service": c.service,
        "google": google(c),
        "tool": call.invocation.tool_name,
        "caller": account(&q.caller_uuid),
        "account": if is_group(&q.account) { con::owner_view(app, c, who) } else { account(&q.account) },
        // What the call really sends, next to the provider's own words about it.
        "arguments": call.params.get("arguments").filter(|_| open),
        "title": q.title,
        "message": q.message,
        "choices": q.choices,
        "answer": q.answer,
        "answered_by": q.answered_by.as_deref().map(account),
        "created_at": q.created_at,
        "expires_at": q.expires_at,
    })
}
/// Google's servers, whose "Always allow" the page can explain exactly.
fn google(c: &ConnectionRecord) -> bool {
    c.url
        .as_deref()
        .and_then(|url| url::Url::parse(url).ok())
        .is_some_and(|url| {
            url.host_str()
                .is_some_and(|h| h.ends_with(".googleapis.com"))
        })
}
/// The open questions the caller can answer, oldest first.
pub async fn list(State(app): State<App>, a: Auth) -> Result<Json<Value>> {
    let mut out = Vec::new();
    for q in app.store.list::<Question>("confirmation", None)? {
        if q.expires_at > now()
            && let Some((call, c)) = answerable(&app, &a.account, &q).await?
            && call.awaits_answer()
        {
            out.push(view(&app, &a.account, &q, &call, &c));
        }
    }
    out.sort_by_key(|v| v["created_at"].as_i64());
    Ok(Json(json!({"data": out})))
}
pub async fn get(State(app): State<App>, a: Auth, Path(id): Path<String>) -> Result<Json<Value>> {
    let (q, call, c) = load(&app, &a.account, &id).await?;
    Ok(Json(json!({"data": view(&app, &a.account, &q, &call, &c)})))
}
/// End the wait of a call, once in all copies: `None` when it was answered, cancelled or
/// closed before.
fn leave(app: &App, id: &str, change: impl FnOnce(&mut CallRecord)) -> Result<Option<CallRecord>> {
    let mut left = false;
    let call = calls::update(app, id, |call| {
        left = call.awaits_answer();
        if left {
            change(call);
        }
        left
    })?;
    Ok(call.filter(|_| left))
}
/// End a waiting call without sending anything.
fn refuse(call: &mut CallRecord, code: &str, message: &str) {
    let recovery = "Do not repeat the call or try another way, unless you are asked to.";
    call.invocation.status = "failed".into();
    call.invocation.completed_at = Some(now());
    call.invocation.error = Some(Error::new(409, code, message, recovery).1);
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AnswerInput {
    /// The `value` of one of the question's choices.
    choice: String,
}
pub async fn answer(
    State(app): State<App>,
    Live(a): Live,
    Path(id): Path<String>,
    Json(input): Json<AnswerInput>,
) -> Result<Json<Value>> {
    let _guard = app.lock(&lock_name(&id)).await?;
    let (mut q, call, c) = load(&app, &a.account, &id).await?;
    if !a.website {
        return Err(Error::new(
            403,
            "website_required",
            "A confirmation can only be answered on the website. A command-line sign-in or another program cannot answer it.",
            &format!(
                "The Carbon opens {} in a browser and answers there. The call goes on waiting.",
                q.url(&app)
            ),
        ));
    }
    let closed = || {
        Error::new(
            409,
            "confirmation_closed",
            "This question was already answered, or the call was cancelled or ran out of time.",
            "Refresh the page to see how it ended.",
        )
    };
    if !call.awaits_answer() || q.expires_at <= now() {
        return Err(closed());
    }
    let choice = (q.choices.iter())
        .find(|c| c.value == input.choice)
        .cloned()
        .ok_or_else(|| Error::bad("Choose one of the answers the service offers."))?;
    let call = if choice.effect == "no" {
        leave(&app, &id, |call| {
            refuse(
                call,
                "confirmation_declined",
                "The answer to the service's confirmation was no. Nothing was done.",
            );
        })?
    } else {
        leave(&app, &id, |call| {
            call.invocation.status = "running".into();
            call.expires_at = now() + call.timeout_ms.div_ceil(1000) as i64;
        })?
    }
    .ok_or_else(closed)?;
    if choice.effect != "no" {
        // The one continuation. A lost answer ends as "unknown" and is never sent again.
        execution::start(&app, call.clone(), None, a.clone(), q.continuation(&choice));
    }
    q.close();
    q.answered_by = Some(a.uuid().into());
    q.answer = Some(choice.label);
    app.store
        .update::<Question>("confirmation", &id, |stored| {
            *stored = q.clone();
            true
        })?;
    Ok(Json(json!({"data": view(&app, &a.account, &q, &call, &c)})))
}

/// Close questions nobody answered in time, tell callers how theirs ended, and drop the
/// ones that closed long ago.
pub async fn sweep(app: &App) -> Result<()> {
    for listed in app.store.list::<Question>("confirmation", None)? {
        let _guard = app.lock(&lock_name(&listed.id)).await?;
        let Some(mut q) = app.store.get::<Question>("confirmation", &listed.id)? else {
            continue;
        };
        let Some(mut call) = app.store.get::<CallRecord>("call", &q.id)? else {
            app.store.delete("confirmation", &q.id)?;
            continue;
        };
        if call.awaits_answer() && q.expires_at <= now() {
            let expired = leave(app, &q.id, |call| {
                refuse(
                    call,
                    "confirmation_expired",
                    "Nobody answered the service's confirmation in time. Nothing was done.",
                );
            })?;
            let Some(expired) = expired else { continue };
            call = expired;
        }
        if call.pending() {
            continue;
        }
        if q.told {
            if q.expires_at + DAY <= now() {
                app.store.delete("confirmation", &q.id)?;
            }
            continue;
        }
        q.close();
        q.told = true;
        q.notification_id = id();
        let caller = q.caller_uuid.clone();
        let sender = (q.answered_by.as_ref())
            .or(q.asked.first())
            .unwrap_or(&caller)
            .clone();
        let recipients: Vec<_> = (sender != caller)
            .then(|| caller.clone())
            .into_iter()
            .collect();
        let message = match &call.invocation.error {
            Some(error) => error.message.clone(),
            None => format!("Read the result: silicon-connect activity show {}", q.id),
        };
        let label = accounts::reference(app, &sender).id;
        let mut notice = notice(
            app,
            &q,
            &call,
            "confirmationAnswered",
            &sender,
            &label,
            &message,
        );
        // The question's page is only for whoever answers it.
        notice.data["url"] = json!(format!("{}/activity/{}", app.config.web_url, q.id));
        app.store.transaction(|tx| {
            tx.replace("confirmation", &q.id, &caller, &q)?;
            let batch = &q.notification_id;
            notice.queue(app, tx, "confirmation", &q.id, batch, &recipients)
        })?;
    }
    Ok(())
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::{
        auth::{WEBSITE_SIGNATURE, WEBSITE_TIMESTAMP},
        copies_tests::{alone, control, on_postgres, soon},
        state::Config,
        test_support::{Fixture, Stub, fixture_with, send},
    };
    use axum::{
        Router,
        body::Body,
        http::{Request, StatusCode},
        response::IntoResponse,
        routing::post,
    };
    use std::sync::Arc;

    /// A provider that asks like Google Workspace: before a tool runs, with "Always allow"
    /// for sending and only one-time choices for trashing.
    pub(crate) fn routes() -> Router<Arc<Stub>> {
        Router::new().route(
            "/workspace-tools",
            post(async |State(stub): State<Arc<Stub>>, Json(v): Json<Value>| {
                let (method, params) = (v["method"].as_str().unwrap(), &v["params"]);
                let reply = |result: Value| {
                    Json(json!({"jsonrpc":"2.0","id":v["id"],"result":result})).into_response()
                };
                let capabilities = &params["_meta"]["io.modelcontextprotocol/clientCapabilities"];
                let (name, state) = (params["name"].as_str(), params["arguments"].to_string());
                match method {
                    "server/discover" => reply(json!({"resultType":"complete","supportedVersions":["2026-07-28"],"capabilities":{"tools":{}},"ttlMs":0,"cacheScope":"private"})),
                    "tools/list" => reply(json!({"resultType":"complete","tools":(["send_message","trash_message","ask_name","lose"].map(|name| json!({"name":name,"inputSchema":{"type":"object"}})))})),
                    "tools/call" if !capabilities["elicitation"]["form"].is_object() => {
                        Json(json!({"jsonrpc":"2.0","id":v["id"],"error":{"code":-32021,"message":"Elicitation is required"}})).into_response()
                    }
                    "tools/call" => {
                        let name = name.unwrap();
                        let mut ran = stub.answers.lock().unwrap();
                        let always = ran.iter().any(|a| a == &format!("{name}:ALLOW_TOOL_ALWAYS"));
                        let answer = &params["inputResponses"]["approval_choice"];
                        let bound = answer["action"] == "accept" && params["requestState"] == state;
                        if bound || always {
                            let choice = answer["content"]["approval_choice"].as_str().unwrap_or("remembered");
                            ran.push(format!("{name}:{choice}"));
                            if name == "lose" {
                                return StatusCode::INTERNAL_SERVER_ERROR.into_response();
                            }
                            return reply(json!({"resultType":"complete","content":[{"type":"text","text":"done"}]}));
                        }
                        let mut field = json!({"type":"string","title":format!("Allow silicon-connect to use {name}?"),"enum":["ALLOW_ONCE","DENY_ONCE"],"enumNames":["Allow once","Don't allow"]});
                        if name == "send_message" {
                            field["enum"] = json!(["ALLOW_ONCE", "ALLOW_AUDIENCE_ALWAYS", "ALLOW_TOOL_ALWAYS", "DENY_ONCE"]);
                            field["enumNames"] = json!(["Allow once", "Always allow for these recipients", "Always allow this tool", "Don't allow"]);
                        }
                        if name == "ask_name" {
                            field = json!({"type":"string","title":"Your name"});
                        }
                        reply(json!({"resultType":"input_required","requestState":state,"inputRequests":{"approval_choice":{"method":"elicitation/create","params":{"mode":"form","message":"**To:** dana@example.com","requestedSchema":{"type":"object","required":["approval_choice"],"properties":{"approval_choice":field}}}}}}))
                    }
                    _ => StatusCode::ACCEPTED.into_response(),
                }
            }),
        )
    }

    struct Desk {
        f: Fixture,
        connection: String,
    }
    impl Desk {
        /// Ada's connection, which her Silicon Scout uses. Bob has nothing to do with it.
        async fn open() -> Self {
            Self::open_on(|_| {}).await
        }
        async fn open_on(database: impl FnOnce(&mut Config)) -> Self {
            let f = fixture_with(|c| {
                c.upstream_origins.insert(c.accounts_backend_url.clone());
                database(c);
            })
            .await;
            f.carbon("Ada", "c:ada");
            f.carbon("Bob", "c:bob");
            f.silicon("Scout", "si:scout", "Ada");
            for who in ["Ada", "Bob", "Scout"] {
                f.auth(who).await;
            }
            let input = json!({"name":"mail","transport":"http","url":format!("{}/workspace-tools", f.url),"auth_mode":"none","visibility":"circle"});
            let (status, body) = f
                .as_("Ada", "POST", "/api/v1/connections", Some(input))
                .await;
            assert_eq!(status, StatusCode::OK, "{body}");
            let connection = body["data"]["id"].as_str().unwrap().into();
            Self { f, connection }
        }
        async fn send(&self, params: Value) -> (StatusCode, Value) {
            let path = format!("/api/v1/connections/{}/mcp", self.connection);
            let input = json!({"method":"tools/call","params":params});
            self.f.as_("Scout", "POST", &path, Some(input)).await
        }
        /// Scout's call, which has to wait. Returns its ID.
        async fn waits(&self, tool: &str, text: &str) -> String {
            let (status, body) = self
                .send(json!({"name":tool,"arguments":{"text":text}}))
                .await;
            assert_eq!(status, StatusCode::CONFLICT, "{body}");
            let error = &body["error"];
            assert_eq!(error["code"], "confirmation_required", "{body}");
            assert_eq!(error["outcome_unknown"], false);
            let message = error["message"].as_str().unwrap();
            assert!(message.contains("c:ada can answer"), "{message}");
            assert!(!body.to_string().contains("requestState"));
            message.rsplit('/').next().unwrap().into()
        }
        async fn page(&self, who: &str, id: &str) -> (StatusCode, Value) {
            let path = format!("/api/v1/confirmations/{id}");
            let (status, body) = self.f.as_(who, "GET", &path, None).await;
            assert!(!body.to_string().contains("request_state"));
            (status, body["data"].clone())
        }
        /// An answer through the website.
        async fn answer(&self, who: &str, id: &str, choice: &str) -> (StatusCode, Value) {
            let token = self.f.token(who);
            let signed = self.signed(now(), &token);
            self.post(id, choice, &token, signed).await
        }
        /// The website's headers for `token`.
        fn signed(&self, at: i64, token: &str) -> [String; 2] {
            let secret = &self.f.app.config.app_secret;
            let signature = silicon_accounts_client::sign_webhook(secret, at, token.as_bytes());
            [at.to_string(), signature]
        }
        async fn post(
            &self,
            id: &str,
            choice: &str,
            token: &str,
            signed: [String; 2],
        ) -> (StatusCode, Value) {
            let request = Self::request(id, choice, token, signed);
            let (status, body) = send(&self.f.app, request).await;
            (status, body["error"]["code"].clone())
        }
        fn request(
            id: &str,
            choice: &str,
            token: &str,
            [timestamp, signature]: [String; 2],
        ) -> Request<Body> {
            Request::post(format!("/api/v1/confirmations/{id}"))
                .header("content-type", "application/json")
                .header("authorization", format!("Bearer {token}"))
                .header(WEBSITE_TIMESTAMP, timestamp)
                .header(WEBSITE_SIGNATURE, signature)
                .body(json!({"choice":choice}).to_string().into())
                .unwrap()
        }
        /// The call once it is over.
        async fn ended(&self, id: &str) -> CallRecord {
            for _ in 0..500 {
                let call: CallRecord = self.f.app.store.get("call", id).unwrap().unwrap();
                if !call.pending() {
                    return call;
                }
                tokio::time::sleep(std::time::Duration::from_millis(10)).await;
            }
            panic!("call {id} did not end");
        }
        fn ran(&self) -> Vec<String> {
            self.f.stub.answers.lock().unwrap().clone()
        }
        /// Tings about confirmations: (type, for, status).
        async fn tings(&self) -> Vec<(String, String, String)> {
            sweep(&self.f.app).await.unwrap();
            ting::deliver_due(&self.f.app).await.unwrap();
            let sent = std::mem::take(&mut *self.f.stub.tings.lock().unwrap());
            let text = |v: &Value| v.as_str().unwrap().to_owned();
            sent.iter()
                .map(|t| {
                    (
                        text(&t["type"]),
                        text(&t["for"]),
                        text(&t["data"]["status"]),
                    )
                })
                .collect()
        }
    }
    fn ting(event: &str, to: &str, status: &str) -> (String, String, String) {
        (format!("silicon-connect.{event}"), to.into(), status.into())
    }

    #[tokio::test]
    async fn a_yes_runs_the_call_once_and_only_its_carbon_can_give_it() {
        let desk = Desk::open().await;
        let id = desk.waits("send_message", "hello").await;
        assert!(desk.ran().is_empty());
        assert_eq!(
            desk.tings().await,
            [ting("confirmationRequested", "Ada", AWAITING)]
        );
        // The same call again is the same question.
        assert_eq!(desk.waits("send_message", "hello").await, id);

        // The Silicon sees that its call waits, and has no way to answer.
        let path = format!("/api/v1/calls/{id}");
        let (_, call) = desk.f.as_("Scout", "GET", &path, None).await;
        assert_eq!(call["data"]["status"], AWAITING);
        assert_eq!(desk.page("Scout", &id).await.0, StatusCode::FORBIDDEN);
        let refused = desk.answer("Scout", &id, "ALLOW_ONCE").await;
        assert_eq!(refused, (StatusCode::FORBIDDEN, json!("carbon_required")));
        let answers = json!({"approval_choice":{"action":"accept","content":{"approval_choice":"ALLOW_ONCE"}}});
        let state = json!({"text":"forged"}).to_string();
        let (_, body) = desk.send(json!({"name":"send_message","arguments":{"text":"forged"},"requestState":state,"inputResponses":answers})).await;
        assert_eq!(body["error"]["code"], "invalid_params", "{body}");
        // Neither can somebody else.
        assert_eq!(desk.page("Bob", &id).await.0, StatusCode::NOT_FOUND);
        assert_eq!(
            desk.answer("Bob", &id, "ALLOW_ONCE").await.0,
            StatusCode::NOT_FOUND
        );
        for (who, count) in [("Ada", 1), ("Bob", 0), ("Scout", 0)] {
            let (_, body) = desk.f.as_(who, "GET", "/api/v1/confirmations", None).await;
            assert_eq!(body["data"].as_array().unwrap().len(), count, "{who}");
        }
        assert!(desk.ran().is_empty());

        // Ada sees the provider's words, what the call really sends, and every choice.
        let (_, page) = desk.page("Ada", &id).await;
        assert_eq!(page["title"], "Allow silicon-connect to use send_message?");
        assert_eq!(page["message"], "**To:** dana@example.com");
        assert_eq!(page["arguments"], json!({"text":"hello"}));
        assert_eq!(page["caller"]["id"], "si:scout");
        assert_eq!(page["open"], true);
        let choices: Vec<_> = (page["choices"].as_array().unwrap().iter())
            .map(|c| (c["label"].as_str().unwrap(), c["effect"].as_str().unwrap()))
            .collect();
        assert_eq!(
            choices,
            [
                ("Allow once", "once"),
                ("Always allow for these recipients", "always"),
                ("Always allow this tool", "always"),
                ("Don't allow", "no")
            ]
        );
        let unknown = desk.answer("Ada", &id, "ALLOW_EVERYTHING").await;
        assert_eq!(unknown.0, StatusCode::BAD_REQUEST);

        // Two clicks, one call.
        let (one, two) = tokio::join!(
            desk.answer("Ada", &id, "ALLOW_ONCE"),
            desk.answer("Ada", &id, "ALLOW_ONCE")
        );
        let mut both = [one, two];
        both.sort_by_key(|(status, _)| *status);
        assert_eq!(both[0].0, StatusCode::OK);
        assert_eq!(
            both[1],
            (StatusCode::CONFLICT, json!("confirmation_closed"))
        );
        let call = desk.ended(&id).await;
        assert_eq!(call.invocation.status, "completed");
        assert_eq!(desk.ran(), ["send_message:ALLOW_ONCE"]);
        assert_eq!(
            desk.tings().await,
            [ting("confirmationAnswered", "Scout", "completed")]
        );
        // The provider's text is gone; who answered what stays for a day.
        let (_, page) = desk.page("Ada", &id).await;
        assert_eq!(page["message"], "");
        assert_eq!(page["arguments"], Value::Null);
        assert_eq!(page["answer"], "Allow once");
        assert_eq!(page["answered_by"]["id"], "c:ada");
        // "Once" was once: the next call asks again.
        assert_ne!(desk.waits("send_message", "hello").await, id);
        assert_eq!(desk.ran().len(), 1);
    }

    #[tokio::test]
    async fn a_carbons_command_line_sign_in_cannot_answer() {
        let desk = Desk::open().await;
        let id = desk.waits("send_message", "hello").await;
        // Ada's own valid token, as her CLI holds it, plain and with everything it could forge.
        let token = desk.f.token("Ada");
        let path = format!("/api/v1/confirmations/{id}");
        let input = Some(json!({"choice":"ALLOW_ONCE"}));
        let (status, body) = desk.f.call("POST", &path, Some(&token), input).await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
        assert_eq!(body["error"]["code"], "website_required");
        let recovery = body["error"]["recovery"].as_str().unwrap();
        assert!(recovery.contains(&format!("/confirmations/{id}")));
        let sign = |secret| silicon_accounts_client::sign_webhook(secret, now(), token.as_bytes());
        for forged in [
            [String::new(), String::new()],
            [now().to_string(), "v1=00".into()],
            [now().to_string(), sign("another secret")],
            [now().to_string(), sign("")],
            // Signed by the website, but for another sign-in, or long ago.
            desk.signed(now(), &desk.f.token("Bob")),
            desk.signed(now() - 3600, &token),
        ] {
            let refused = desk.post(&id, "ALLOW_ONCE", &token, forged).await;
            assert_eq!(refused, (StatusCode::FORBIDDEN, json!("website_required")));
        }
        // Nothing happened, and the call still waits for her answer on the website.
        assert!(desk.ran().is_empty());
        let call: CallRecord = desk.f.app.store.get("call", &id).unwrap().unwrap();
        assert!(call.awaits_answer());
        assert_eq!(desk.page("Ada", &id).await.1["open"], true);
        let answered = desk.answer("Ada", &id, "ALLOW_ONCE").await;
        assert_eq!(answered.0, StatusCode::OK);
        assert_eq!(desk.ended(&id).await.invocation.status, "completed");
        assert_eq!(desk.ran(), ["send_message:ALLOW_ONCE"]);
    }

    #[tokio::test]
    async fn always_allow_is_the_providers_and_ends_its_questions() {
        let desk = Desk::open().await;
        let id = desk.waits("send_message", "first").await;
        let answered = desk.answer("Ada", &id, "ALLOW_TOOL_ALWAYS").await;
        assert_eq!(answered.0, StatusCode::OK);
        assert_eq!(desk.ended(&id).await.invocation.status, "completed");
        let next = json!({"name":"send_message","arguments":{"text":"second"}});
        let (status, body) = desk.send(next.clone()).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(
            desk.ran(),
            ["send_message:ALLOW_TOOL_ALWAYS", "send_message:remembered"]
        );
        // Silicon Connect's own permissions still decide first.
        let path = format!("/api/v1/connections/{}/policies", desk.connection);
        let off = json!({"tool":"send_message","enabled":false,"account":null});
        let (status, body) = desk.f.as_("Ada", "PUT", &path, Some(off)).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(desk.send(next).await.0, StatusCode::FORBIDDEN);
        assert_eq!(desk.ran().len(), 2);
    }

    #[tokio::test]
    async fn a_tool_does_not_run_after_a_sign_out_that_nobody_told_us_about() {
        let desk = Desk::open().await;
        let id = desk.waits("send_message", "first").await;
        desk.answer("Ada", &id, "ALLOW_TOOL_ALWAYS").await;
        desk.ended(&id).await;
        let token = desk.f.token("Scout");
        let path = format!("/api/v1/connections/{}/mcp", desk.connection);
        let call = |text: &str| {
            Some(
                json!({"method":"tools/call","params":{"name":"send_message","arguments":{"text":text}}}),
            )
        };
        let (status, body) = desk.f.call("POST", &path, Some(&token), call("a")).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(desk.ran().len(), 2);
        desk.f.stub.inactive.lock().unwrap().insert(token.clone());
        let (status, body) = desk.f.call("POST", &path, Some(&token), call("b")).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED, "{body}");
        assert_eq!(body["error"]["code"], "sign_in_revoked");
        assert_eq!(body["error"]["outcome_unknown"], false);
        assert_eq!(desk.ran().len(), 2);
    }

    #[tokio::test]
    async fn a_no_and_no_answer_send_nothing() {
        let desk = Desk::open().await;
        // Trashing offers one-time choices only.
        let id = desk.waits("trash_message", "old").await;
        let (_, page) = desk.page("Ada", &id).await;
        let effects: Vec<_> = (page["choices"].as_array().unwrap().iter())
            .map(|c| c["effect"].as_str().unwrap())
            .collect();
        assert_eq!(effects, ["once", "no"]);
        assert_eq!(
            desk.answer("Ada", &id, "ALLOW_TOOL_ALWAYS").await.0,
            StatusCode::BAD_REQUEST
        );
        assert_eq!(desk.answer("Ada", &id, "DENY_ONCE").await.0, StatusCode::OK);
        let error = desk.ended(&id).await.invocation.error.unwrap();
        assert_eq!(error.code, "confirmation_declined");
        assert!(!error.outcome_unknown);
        assert_eq!(
            desk.tings().await,
            [ting("confirmationAnswered", "Scout", "failed")],
            "the unsent request for an answer is dropped"
        );

        let id = desk.waits("send_message", "late").await;
        desk.tings().await;
        let app = &desk.f.app;
        let age = |seconds: i64| {
            app.store
                .update::<Question>("confirmation", &id, |q| {
                    q.expires_at = now() - seconds;
                    true
                })
                .unwrap();
        };
        age(0);
        let late = desk.answer("Ada", &id, "ALLOW_ONCE").await;
        assert_eq!(late, (StatusCode::CONFLICT, json!("confirmation_closed")));
        assert_eq!(
            desk.tings().await,
            [ting("confirmationAnswered", "Scout", "failed")]
        );
        let error = desk.ended(&id).await.invocation.error.unwrap();
        assert_eq!(error.code, "confirmation_expired");
        assert!(!error.outcome_unknown);
        assert_eq!(desk.page("Ada", &id).await.1["open"], false);
        age(DAY);
        assert!(desk.tings().await.is_empty());
        assert_eq!(desk.page("Ada", &id).await.0, StatusCode::NOT_FOUND);

        // A cancelled call cannot be answered, and a prompt that wants typing is refused.
        let id = desk.waits("send_message", "never mind").await;
        let path = format!("/api/v1/calls/{id}/cancel");
        let (_, body) = desk.f.as_("Scout", "POST", &path, None).await;
        assert_eq!(body["data"]["error"]["outcome_unknown"], false, "{body}");
        let closed = desk.answer("Ada", &id, "ALLOW_ONCE").await;
        assert_eq!(closed.0, StatusCode::CONFLICT);
        let (_, body) = desk.send(json!({"name":"ask_name","arguments":{}})).await;
        assert_eq!(body["error"]["code"], "unsupported_client_capability");
        assert_eq!(body["error"]["outcome_unknown"], false);
        assert!(desk.ran().is_empty());
    }

    #[tokio::test]
    async fn a_waiting_call_survives_a_restart_and_a_lost_answer_is_not_repeated() {
        let desk = Desk::open().await;
        let id = desk.waits("lose", "x").await;
        calls::end_own(&desk.f.app).unwrap();
        calls::find_pending(&desk.f.app).unwrap();
        calls::end_earlier(&desk.f.app).unwrap();
        assert_eq!(
            desk.answer("Ada", &id, "ALLOW_ONCE").await.0,
            StatusCode::OK
        );
        let call = desk.ended(&id).await;
        assert_eq!(call.invocation.status, "unknown");
        assert!(call.invocation.error.unwrap().outcome_unknown);
        assert_eq!(
            desk.answer("Ada", &id, "ALLOW_ONCE").await.0,
            StatusCode::CONFLICT
        );
        assert_eq!(desk.ran(), ["lose:ALLOW_ONCE"]);
        assert_eq!(
            desk.tings().await,
            [ting("confirmationAnswered", "Scout", "unknown")]
        );
        // Access that ended while the call waited ends the call.
        let id = desk.waits("send_message", "x").await;
        let path = format!("/api/v1/connections/{}", desk.connection);
        assert_eq!(
            desk.f.as_("Ada", "DELETE", &path, None).await.0,
            StatusCode::OK
        );
        assert_eq!(desk.ended(&id).await.invocation.status, "cancelled");
        assert_eq!(
            desk.answer("Ada", &id, "ALLOW_ONCE").await.0,
            StatusCode::NOT_FOUND
        );
        assert_eq!(desk.ran().len(), 1);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    #[ignore = "requires CONNECT_TEST_DATABASE_URL pointing to a disposable *_test database"]
    async fn postgres_copies_take_one_answer_to_a_call_that_outlived_its_copy() {
        let _alone = alone().await;
        let desk = Desk::open_on(on_postgres).await;
        let id = desk.waits("send_message", "hello").await;
        // Its copy stops, an update runs `migrate`, and every other copy seems gone too.
        calls::end_own(&desk.f.app).unwrap();
        App::migrate((*desk.f.app.config).clone()).unwrap();
        control("UPDATE connect.pending_calls SET alive_until=0 WHERE alive_until IS NOT NULL");
        let copies = [(); 2].map(|()| App::new((*desk.f.app.config).clone()).unwrap());
        for copy in &copies {
            calls::end_abandoned(copy).unwrap();
        }
        assert_eq!(desk.page("Ada", &id).await.1["open"], true);

        // Two answers at the same moment, on the two new copies.
        let token = desk.f.token("Ada");
        let answers = copies.clone().map(|copy| {
            let request = Desk::request(&id, "ALLOW_ONCE", &token, desk.signed(now(), &token));
            tokio::spawn(async move { send(&copy, request).await.0 })
        });
        let mut statuses = Vec::new();
        for answer in answers {
            statuses.push(soon("the answer", answer).await.unwrap());
        }
        statuses.sort();
        assert_eq!(statuses, [StatusCode::OK, StatusCode::CONFLICT]);
        assert_eq!(desk.ended(&id).await.invocation.status, "completed");
        assert_eq!(desk.ran(), ["send_message:ALLOW_ONCE"]);
        assert!(calls::pending(&copies[0], None).unwrap().is_empty());

        // The copy that took an answer is gone before the provider replied: unknown, not again.
        let id = desk.waits("send_message", "again").await;
        leave(&copies[0], &id, |call| {
            call.invocation.status = "running".into();
        })
        .unwrap()
        .unwrap();
        calls::end_abandoned(&copies[1]).unwrap();
        assert_eq!(calls::pending(&copies[1], None).unwrap().len(), 1);
        control("UPDATE connect.pending_calls SET alive_until=0");
        calls::end_abandoned(&copies[1]).unwrap();
        assert_eq!(desk.ended(&id).await.invocation.status, "unknown");
        assert_eq!(desk.ran().len(), 1);
    }

    #[tokio::test]
    async fn an_organizations_admins_answer_for_its_account() {
        let mut desk = Desk::open().await;
        let f = &desk.f;
        for (uuid, id, role) in [
            ("Alice", "c:alice.studio", "admin"),
            ("Bert", "c:bert.studio", "member"),
        ] {
            f.carbon(uuid, id);
            f.stub
                .roles
                .lock()
                .unwrap()
                .insert(uuid.into(), role.into());
        }
        let input = json!({"name":"team-mail","transport":"http","url":format!("{}/workspace-tools", f.url),"auth_mode":"shared","owner":"organization:studio","visibility":"organization:studio"});
        let (status, body) = f
            .as_("Alice", "POST", "/api/v1/connections", Some(input))
            .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        desk.connection = body["data"]["id"].as_str().unwrap().into();
        let path = format!("/api/v1/connections/{}", desk.connection);
        let account = json!({"kind":"bearer","secret":"provider-token","label":"Team"});
        let saved = desk
            .f
            .as_("Alice", "POST", &format!("{path}/account"), Some(account))
            .await;
        assert_eq!(saved.0, StatusCode::OK, "{}", saved.1);
        let input = json!({"method":"tools/call","params":{"name":"send_message","arguments":{"text":"x"}}});
        let (_, body) = desk
            .f
            .as_("Bert", "POST", &format!("{path}/mcp"), Some(input))
            .await;
        let message = body["error"]["message"].as_str().unwrap();
        assert!(message.contains("c:alice.studio can answer"), "{body}");
        // It needs Bert's sign-in to go on, so it closes with it.
        assert!(message.contains("minutes"), "{message}");
        let id = message.rsplit('/').next().unwrap().to_owned();
        assert_eq!(
            desk.tings().await,
            [ting("confirmationRequested", "Alice", AWAITING)]
        );
        assert_eq!(desk.page("Bert", &id).await.0, StatusCode::NOT_FOUND);
        let (_, page) = desk.page("Alice", &id).await;
        assert_eq!(page["account"]["display_name"], "Studio");
        assert_eq!(
            desk.answer("Alice", &id, "ALLOW_ONCE").await.0,
            StatusCode::OK
        );
        assert_eq!(desk.ended(&id).await.invocation.status, "completed");
        assert_eq!(
            desk.tings().await,
            [ting("confirmationAnswered", "Bert", "completed")]
        );
    }

    #[tokio::test]
    async fn an_accounts_owner_answers_on_a_connection_of_work() {
        for (owner, role) in [
            ("organization:studio", "admin"),
            ("team:studio/design", "team_admin"),
        ] {
            let desk = Desk::open().await;
            let f = &desk.f;
            f.carbon("Alice", "c:alice.studio");
            f.carbon("Bert", "c:bert.studio");
            f.carbon("Cleo", "c:cleo.studio");
            f.silicon("Pixel", "si:pixel.studio", "Bert");
            for (who, role) in [
                ("Alice", role),
                ("Bert", "member"),
                ("Cleo", "member"),
                ("Pixel", "member"),
            ] {
                let mut roles = f.stub.roles.lock().unwrap();
                roles.insert(who.into(), role.into());
            }
            for who in ["Alice", "Bert", "Cleo", "Pixel"] {
                f.auth(who).await;
            }
            let input = json!({"name":"own-mail","transport":"http","url":format!("{}/workspace-tools", f.url),"auth_mode":"per-user","owner":owner,"visibility":owner});
            let (status, body) = f
                .as_("Alice", "POST", "/api/v1/connections", Some(input))
                .await;
            assert_eq!(status, StatusCode::OK, "{body}");
            let path = format!(
                "/api/v1/connections/{}",
                body["data"]["id"].as_str().unwrap()
            );
            // Bert's own call, and the call of Bert's Silicon, each with its own account.
            for (ran, caller) in ["Bert", "Pixel"].into_iter().enumerate() {
                let account = json!({"kind":"bearer","secret":format!("token-of-{caller}")});
                let (status, body) = f
                    .as_(caller, "POST", &format!("{path}/account"), Some(account))
                    .await;
                assert_eq!(status, StatusCode::OK, "{body}");
                let input = json!({"method":"tools/call","params":{"name":"send_message","arguments":{"text":"private"}}});
                let (status, body) = f
                    .as_(caller, "POST", &format!("{path}/mcp"), Some(input))
                    .await;
                assert_eq!(status, StatusCode::CONFLICT, "{body}");
                let message = body["error"]["message"].as_str().unwrap();
                let id = message.rsplit('/').next().unwrap().to_owned();
                // Neither an admin nor another member sees or answers it.
                for who in ["Alice", "Cleo"] {
                    let (seen, page) = desk.page(who, &id).await;
                    let (answered, _) = desk.answer(who, &id, "ALLOW_ONCE").await;
                    assert_eq!(
                        (seen, answered),
                        (StatusCode::NOT_FOUND, StatusCode::NOT_FOUND),
                        "{owner}: {who} and the call of {caller}: {page}"
                    );
                    for list in ["confirmations", "calls"] {
                        let list = format!("/api/v1/{list}");
                        let (status, body) = f.as_(who, "GET", &list, None).await;
                        assert_eq!((status, &body["data"]), (StatusCode::OK, &json!([])));
                    }
                    let call = format!("/api/v1/calls/{id}");
                    let (status, _) = f.as_(who, "GET", &call, None).await;
                    assert_eq!(status, StatusCode::NOT_FOUND);
                }
                assert_eq!(desk.ran().len(), ran);
                // Only Bert hears of it, and not when the call was Bert's own.
                let own = caller == "Bert";
                let who = if own { "You" } else { "c:bert.studio" };
                assert!(message.contains(&format!("{who} can answer")), "{message}");
                let mut asked = vec![ting("confirmationRequested", "Bert", AWAITING)];
                asked.retain(|_| !own);
                assert_eq!(desk.tings().await, asked);
                if !own {
                    assert_eq!(desk.page(caller, &id).await.0, StatusCode::FORBIDDEN);
                }
                let (_, page) = desk.page("Bert", &id).await;
                assert_eq!(page["arguments"], json!({"text":"private"}));
                assert_eq!(page["account"]["uuid"], caller);
                let answered = desk.answer("Bert", &id, "ALLOW_ONCE").await;
                assert_eq!(answered.0, StatusCode::OK);
                assert_eq!(desk.ended(&id).await.invocation.status, "completed");
                assert_eq!(desk.ran().len(), ran + 1);
                let mut told = vec![ting("confirmationAnswered", caller, "completed")];
                told.retain(|_| !own);
                assert_eq!(desk.tings().await, told);
            }
        }
    }
}
