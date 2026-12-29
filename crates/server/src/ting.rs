//! Share changes and their Ting outbox event commit together. Hooks are a recipient-side Ting option.
use crate::{
    auth::Auth,
    error::{Error, Result},
    people::user_proof,
    state::{App, id, now},
    store::{ENV, RawTx},
};
use axum::{Json, extract::State};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use silicon_accounts_client::types::IssueAppVerification;

const TING: &str = "ting";
const TYPES: [(&str, &str); 10] = [
    (
        "connectionShared",
        "A Carbon or Silicon shared a Silicon Connect connection with you.",
    ),
    (
        "directoryEntryShared",
        "A Carbon or Silicon shared a Silicon Connect directory entry with you.",
    ),
    (
        "permissionRequested",
        "A Carbon or Silicon asks to use a service or connection of yours.",
    ),
    (
        "permissionDecided",
        "Your request to use tools of a connection was answered.",
    ),
    (
        "releaseRequested",
        "Somebody asks to publish an MCP in the Silicon Connect catalog.",
    ),
    (
        "releaseReviewed",
        "Your request to publish an MCP was reviewed.",
    ),
    (
        "serviceAnswered",
        "A service you asked for was added to Silicon Connect, or declined.",
    ),
    (
        "confirmationRequested",
        "A service wants your confirmation before it runs a tool with your account.",
    ),
    (
        "confirmationAnswered",
        "A call of yours that waited for a confirmation ended.",
    ),
    (
        "bugReported",
        "Somebody reported a problem with Silicon Connect.",
    ),
];
fn unavailable() -> Error {
    Error::new(
        503,
        "ting_unavailable",
        "Silicon Ting could not complete the request.",
        "Try again or check your subscription in Silicon Ting.",
    )
}
async fn app_proof(app: &App, scope: &str) -> Result<String> {
    let proof = app
        .accounts
        .app()
        .issue_app_verification(
            &IssueAppVerification {
                receiving_app: TING.into(),
                scopes: vec![scope.into()],
                access_ttl_seconds: Some(180),
            },
            Some(&id()),
        )
        .await
        .map_err(|_| unavailable())?;
    Ok(proof.proof_token.expose().into())
}
async fn post(app: &App, path: &str, proof: &str, body: &Value) -> Result<Value> {
    let reply = send(app, path, proof, body).await?;
    if !reply.status().is_success() {
        return Err(unavailable());
    }
    reply.json().await.map_err(|_| unavailable())
}
async fn send(app: &App, path: &str, proof: &str, body: &Value) -> Result<reqwest::Response> {
    app.http
        .post(format!("{}{path}", app.config.ting_backend_url))
        .bearer_auth(proof)
        .json(body)
        .send()
        .await
        .map_err(|_| unavailable())
}
fn enrollment(app: &App, subscribed: bool) -> Json<Value> {
    Json(json!({"data":{"subscribed":subscribed,"manage_url":app.config.ting_url}}))
}

// The registered ID belongs to this Silicon Connect account. A recipient can also revoke
// it directly in Ting, so its active state comes from the delivering service.
async fn active_subscription(app: &App, a: &Auth) -> Result<Option<String>> {
    let Some(id) = app.store.get::<String>("ting_subscription", a.uuid())? else {
        return Ok(None);
    };
    let token = app_proof(app, "subscriptions.read").await?;
    let result = post(
        app,
        "/v1/subscriptions/query",
        &token,
        &json!({
            "app_id":app.config.app_id,"for":a.uuid(),"limit":100
        }),
    )
    .await?;
    let items = result["items"].as_array().ok_or_else(unavailable)?;
    Ok(items
        .iter()
        .any(|v| {
            v["id"] == id
                && v["for"] == a.uuid()
                && v["app_id"] == app.config.app_id
                && v["active"] == true
        })
        .then_some(id))
}

pub async fn subscription(State(app): State<App>, a: Auth) -> Result<Json<Value>> {
    Ok(enrollment(
        &app,
        active_subscription(&app, &a).await?.is_some(),
    ))
}
pub async fn unsubscribe(State(app): State<App>, a: Auth) -> Result<Json<Value>> {
    let _guard = app.lock(&format!("ting-subscription:{}", a.uuid())).await?;
    if let Some(id) = active_subscription(&app, &a).await? {
        let token = app_proof(&app, "subscriptions.revoke").await?;
        post(
            &app,
            "/v1/subscriptions/revoke",
            &token,
            &json!({"app_id":app.config.app_id,"id":id}),
        )
        .await?;
    }
    app.store.delete("ting_subscription", a.uuid())?;
    app.store.put(
        "ting_opt_out",
        a.uuid(),
        ENV,
        a.uuid(),
        a.uuid(),
        None,
        &true,
        None,
    )?;
    Ok(enrollment(&app, false))
}
/// Subscribe somebody who starts something they will be told about, unless they
/// subscribed before or turned Tings off. Never delays or fails their request.
pub fn ensure(app: &App, a: Auth) {
    let known = |kind| matches!(app.store.get::<Value>(kind, a.uuid()), Ok(Some(_)) | Err(_));
    if known("ting_subscription") || known("ting_opt_out") {
        return;
    }
    let app = app.clone();
    tokio::spawn(async move {
        if let Err(error) = subscribe(&app, &a).await {
            tracing::warn!(code = %error.1.code, "Could not subscribe an account to Tings");
        }
    });
}
pub async fn enroll(State(app): State<App>, a: Auth) -> Result<Json<Value>> {
    subscribe(&app, &a).await?;
    app.store.delete("ting_opt_out", a.uuid())?;
    Ok(enrollment(&app, true))
}
async fn subscribe(app: &App, a: &Auth) -> Result<()> {
    let _guard = app.lock(&format!("ting-subscription:{}", a.uuid())).await?;
    let token = user_proof(app, a, TING, &["subscriptions.register"]).await?;
    let result = post(
        app,
        "/v1/subscriptions",
        &token,
        &json!({"app_id":app.config.app_id,"for":a.uuid()}),
    )
    .await?;
    let sub = result["id"]
        .as_str()
        .or_else(|| result.pointer("/subscription/id").and_then(Value::as_str))
        .ok_or_else(unavailable)?;
    app.store.put(
        "ting_subscription",
        a.uuid(),
        ENV,
        a.uuid(),
        a.uuid(),
        None,
        &sub,
        None,
    )
}

struct ShareKind {
    record: &'static str,
    event: &'static str,
    page: &'static str,
}
#[derive(Clone, Copy)]
pub enum Share {
    Connection,
    Directory,
}
impl Share {
    fn kind(self) -> ShareKind {
        match self {
            Self::Connection => ShareKind {
                record: "grant",
                event: "connectionShared",
                page: "connections",
            },
            Self::Directory => ShareKind {
                record: "directory_grant",
                event: "directoryEntryShared",
                page: "directory",
            },
        }
    }
}
#[derive(Serialize, Deserialize)]
struct Event {
    id: String,
    /// The `notification_id` of the record it is about. When the record has moved
    /// on, the event is dropped instead of delivered late.
    batch: String,
    kind: String,
    grant_key: String,
    recipient: String,
    created: i64,
    next: i64,
    attempts: u32,
    body: Value,
}

pub struct ShareDetails<'a> {
    pub kind: Share,
    pub owner: &'a str,
    pub recipient: &'a str,
    pub sender: &'a str,
    pub resource_id: &'a str,
    pub name: &'a str,
}
/// Returns the committed grant, including on a concurrent or repeated invitation.
pub fn grant<T: Serialize + serde::de::DeserializeOwned>(
    app: &App,
    key: &str,
    details: ShareDetails<'_>,
    grant: &T,
) -> Result<T> {
    let ShareDetails {
        kind,
        owner,
        recipient,
        sender,
        resource_id,
        name,
    } = details;
    let kind = kind.kind();
    let batch = id();
    let url = if kind.page == "directory" {
        format!("{}/directory", app.config.web_url)
    } else {
        format!("{}/connections/{}", app.config.web_url, resource_id)
    };
    let notice = Notice {
        event: kind.event,
        sender,
        data: json!({"resource_id":resource_id,"name":name,"url":url}),
    };
    let mut value = serde_json::to_value(grant)?;
    value["notification_id"] = json!(batch);
    app.store.transaction(|tx| {
        if tx.insert(kind.record, key, owner, owner, &value)? {
            let to = [recipient.to_owned()];
            notice.queue(app, tx, kind.record, key, &batch, &to)?;
        }
        Ok(())
    })?;
    app.store.get(kind.record, key)?.ok_or_else(Error::missing)
}
/// Something to tell several accounts about one record.
pub struct Notice<'a> {
    pub event: &'a str,
    pub sender: &'a str,
    pub data: Value,
}
impl Notice<'_> {
    /// Add it to the outbox in the transaction that changes the record. `batch` must
    /// be the record's new `notification_id`.
    pub fn queue(
        &self,
        app: &App,
        tx: &RawTx<'_, '_>,
        kind: &str,
        key: &str,
        batch: &str,
        recipients: &[String],
    ) -> Result<()> {
        for recipient in recipients {
            let event = Event {
                id: id(),
                batch: batch.into(),
                kind: kind.into(),
                grant_key: key.into(),
                recipient: recipient.clone(),
                created: now(),
                next: now(),
                attempts: 0,
                body: Value::Null,
            };
            let body = json!({"type":format!("{}.{}",app.config.app_id,self.event),"for":recipient,"from":self.sender,"key":event.id,"data":self.data,"metadata":{"url":self.data["url"]}});
            let event = Event { body, ..event };
            tx.insert(
                "ting_event",
                &event.id,
                recipient,
                recipient,
                &serde_json::to_value(&event)?,
            )?;
        }
        Ok(())
    }
}

/// Tell Ting which kinds of Tings we send: one copy, once for this version and day.
async fn register(app: &App) -> Result<()> {
    let done = format!("ting-types:{}", env!("CARGO_PKG_VERSION"));
    let _guard = app.lock("ting-types").await?;
    if app.store.kept::<bool>(&done)?.is_some() {
        return Ok(());
    }
    let proof = app_proof(app, "types.manage").await?;
    for (name, description) in TYPES {
        let schema = json!({"type":"object","additionalProperties":false,"properties":{"resource_id":{"type":"string"},"name":{"type":"string"},"url":{"type":"string"},"account":{"type":"string"},"tools":{"type":"array","items":{"type":"string"}},"message":{"type":"string"},"status":{"type":"string"}},"required":["resource_id","name","url"]});
        let body = json!({"type":format!("{}.{}",app.config.app_id,name),"description":description,"schema":schema});
        let path = format!("/v1/apps/{}/types", app.config.app_id);
        let reply = send(app, &path, &proof, &body).await?;
        let status = reply.status().as_u16();
        if reply.status().is_success() {
            continue;
        }
        let answer: Value = reply.json().await.unwrap_or_default();
        // Ting keeps the definition it knows until an author of the app changes it there.
        // Tings of that kind still arrive, so this must not stop all of them.
        if answer["error"]["code"] == "type_exists" {
            tracing::warn!(
                kind = name,
                "Ting keeps an older definition of this kind of Ting"
            );
            continue;
        }
        tracing::warn!(kind = name, status, "Ting refused a kind of Ting");
        return Err(unavailable());
    }
    app.store.keep(&done, &true, now() + 86400)
}
pub(crate) async fn deliver_due(app: &App) -> Result<()> {
    let due: Vec<_> = app
        .store
        .list::<Event>("ting_event", None)?
        .into_iter()
        .filter(|e| e.next <= now())
        .take(32)
        .collect();
    if due.is_empty() {
        return Ok(());
    }
    let proof = app_proof(app, "tings.send").await?;
    for mut event in due {
        if app.stopping.is_cancelled() {
            break;
        }
        // This write decides which copy sends it. If that copy stops halfway, it is due
        // again after a minute, and Ting knows it by its key.
        let mut mine = false;
        app.store.update::<Event>("ting_event", &event.id, |e| {
            mine = e.next <= now();
            if mine {
                e.next = now() + 60;
            }
            mine
        })?;
        if !mine {
            continue;
        }
        let current = app.store.get::<Value>(&event.kind, &event.grant_key)?;
        if current.as_ref().and_then(|g| g["notification_id"].as_str()) != Some(&event.batch)
            || now() - event.created >= 13 * 86400
        {
            app.store.delete("ting_event", &event.id)?;
            continue;
        }
        if post(app, "/v1/tings", &proof, &event.body).await.is_ok() {
            app.store.delete("ting_event", &event.id)?;
        } else {
            event.attempts = event.attempts.saturating_add(1);
            event.next = now() + (5_i64 << event.attempts.min(9)).min(1800);
            app.store.update::<Event>("ting_event", &event.id, |e| {
                e.next = event.next;
                e.attempts = event.attempts;
                true
            })?;
        }
    }
    Ok(())
}
pub async fn worker(app: App) {
    let mut ready = false;
    loop {
        // One copy at a time.
        let swept = match app.store.claim("confirmations", 4) {
            Ok(true) => crate::confirmations::sweep(&app).await,
            Ok(false) => Ok(()),
            Err(error) => Err(error),
        };
        if let Err(e) = swept {
            tracing::warn!(code=%e.1.code,"Closing old confirmations will retry");
        }
        if !ready {
            let registered = register(&app).await;
            ready = registered.is_ok();
            if let Err(e) = registered {
                tracing::warn!(code=%e.1.code,"Telling Ting our kinds of Tings will retry");
            }
        }
        if ready && let Err(e) = deliver_due(&app).await {
            tracing::warn!(code=%e.1.code,"Ting delivery will retry");
        }
        tokio::select! {_=app.stopping.cancelled()=>break,_=tokio::time::sleep(std::time::Duration::from_secs(if ready {5} else {60}))=>{}}
    }
}
