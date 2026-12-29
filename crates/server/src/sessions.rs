//! Sessions at MCP servers that stay open for the next call, and the tools those servers
//! listed. Only in the memory of this copy.
//!
//! A call borrows a session and has it alone until it ends. The key says for whom it is: one
//! caller, one connection in one version, one provider account with exactly this sign-in. So
//! nobody else can get it, and whoever signs in anew or renews starts a new one. Every call
//! still checks all rights itself; a session only saves opening it.
use crate::{
    connections::ConnectionRecord,
    state::{App, hash},
};
use serde_json::Value;
use silicon_connect_mcp::{Catalog, Endpoint, McpSession, NetworkPolicy};
use std::{
    collections::{HashMap, HashSet},
    sync::{Arc, Mutex, MutexGuard, PoisonError},
    time::{Duration, Instant},
};

/// A session ends after this long, so its server's address is checked again.
const LIFE: Duration = Duration::from_secs(600);
/// It ends earlier when nobody used it for this long.
const QUIET: Duration = Duration::from_secs(300);
/// How many sessions wait at most, for one key and for all.
const EACH: usize = 4;
const ALL: usize = 256;
/// Tools are remembered as long as their server allows, or this long if it says nothing.
const REMEMBER: Duration = Duration::from_secs(600);
const REMEMBER_AT_MOST: Duration = Duration::from_secs(3600);
/// Larger lists are not remembered, and all together take at most this many bytes.
const LARGEST: usize = 1024 * 1024;
const LISTS: usize = 32 * LARGEST;
/// How long a server that needed the older handshake gets it at once.
const OLDER: Duration = Duration::from_secs(86_400);
/// Other copies hear with this and an ID to close what belongs to it.
const CLOSE: &str = "close-sessions:";

#[derive(Clone, PartialEq, Eq, Hash)]
pub struct Key {
    connection: String,
    version: i64,
    caller: String,
    account: Option<String>,
    /// Of the address, the headers and the credential.
    sign_in: String,
    local: bool,
}
impl Key {
    pub fn new(
        c: &ConnectionRecord,
        caller: &str,
        account: Option<&str>,
        endpoint: &Endpoint,
        policy: NetworkPolicy,
    ) -> Self {
        Self {
            connection: c.id.clone(),
            version: c.version,
            caller: caller.into(),
            account: account.map(Into::into),
            sign_in: hash(&serde_json::to_string(endpoint).expect("an endpoint is JSON")),
            local: policy == NetworkPolicy::LocalHost,
        }
    }
    fn belongs_to(&self, id: &str) -> bool {
        self.connection == id || self.caller == id || self.account.as_deref() == Some(id)
    }
    /// Whether `newer` took its place: the same caller and connection, another sign-in or version.
    fn replaced_by(&self, newer: &Self) -> bool {
        self != newer && self.connection == newer.connection && self.caller == newer.caller
    }
}
/// A session in use.
pub struct Open {
    pub session: McpSession,
    opened: Instant,
    /// Whether an earlier call used it.
    pub reused: bool,
    /// What `Inner::closings` was when it was taken.
    closings: u64,
}
struct Waiting {
    session: McpSession,
    opened: Instant,
    since: Instant,
}
impl Waiting {
    fn over(&self) -> bool {
        self.session.is_closed() || self.opened.elapsed() > LIFE || self.since.elapsed() > QUIET
    }
}
struct Listed {
    catalog: Arc<Catalog>,
    until: Instant,
    size: usize,
}
#[derive(Default)]
struct Inner {
    waiting: HashMap<Key, Vec<Waiting>>,
    lists: HashMap<Key, Listed>,
    older: HashMap<String, Instant>,
    /// Goes up when sessions had to close: what was in use then does not come back.
    closings: u64,
}
#[derive(Default)]
pub struct Sessions(Mutex<Inner>);
impl Sessions {
    fn inner(&self) -> MutexGuard<'_, Inner> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
    /// A session for `key` that waits, if there is one.
    pub fn take(&self, app: &App, key: &Key) -> Option<Open> {
        let mut inner = self.inner();
        let closings = inner.closings;
        let mut ended = inner.remove(|other| other.replaced_by(key));
        inner.lists.retain(|other, _| !other.replaced_by(key));
        let mut found = None;
        while let Some(waiting) = inner.waiting.get_mut(key).and_then(Vec::pop) {
            if waiting.over() {
                ended.push(waiting.session);
                continue;
            }
            found = Some(Open {
                session: waiting.session,
                opened: waiting.opened,
                reused: true,
                closings,
            });
            break;
        }
        drop(inner);
        close(app, ended);
        found
    }
    /// What `opened` needs to know from before the session is opened.
    pub fn closings(&self) -> u64 {
        self.inner().closings
    }
    pub fn opened(&self, url: &str, session: McpSession, closings: u64) -> Open {
        let mut inner = self.inner();
        match session.legacy() {
            true => inner.older.insert(hash(url), Instant::now()),
            false => inner.older.remove(&hash(url)),
        };
        drop(inner);
        Open {
            session,
            opened: Instant::now(),
            reused: false,
            closings,
        }
    }
    /// Whether the server at `url` needed the older handshake.
    pub fn older(&self, url: &str) -> bool {
        let inner = self.inner();
        let since = inner.older.get(&hash(url));
        since.is_some_and(|since| since.elapsed() < OLDER)
    }
    /// The call is over and the session still good: keep it for the next one.
    pub fn give_back(&self, app: &App, key: Key, open: Open) {
        let mut inner = self.inner();
        if open.session.tools_changed() {
            inner.lists.remove(&key);
        }
        let all: usize = inner.waiting.values().map(Vec::len).sum();
        let same = inner.waiting.get(&key).map_or(0, Vec::len);
        if open.closings != inner.closings
            || open.session.is_closed()
            || open.opened.elapsed() > LIFE
            || same >= EACH
            || all >= ALL
            || app.stopping.is_cancelled()
        {
            drop(inner);
            return close(app, vec![open.session]);
        }
        inner.waiting.entry(key).or_default().push(Waiting {
            session: open.session,
            opened: open.opened,
            since: Instant::now(),
        });
    }
    /// The tools that the server listed for `key`.
    pub fn listed(&self, key: &Key) -> Option<Arc<Catalog>> {
        let mut inner = self.inner();
        let changed = |waiting: &Vec<Waiting>| waiting.iter().any(|w| w.session.tools_changed());
        if inner.waiting.get(key).is_some_and(changed) {
            inner.lists.remove(key);
        }
        let listed = inner.lists.get(key)?;
        (listed.until > Instant::now()).then(|| listed.catalog.clone())
    }
    pub fn remember(&self, key: &Key, catalog: Arc<Catalog>) {
        let allowed = catalog.remember.unwrap_or(REMEMBER).min(REMEMBER_AT_MOST);
        let size = serde_json::to_vec(&catalog.tools).map_or(usize::MAX, |all| all.len());
        let mut inner = self.inner();
        inner.lists.remove(key);
        if allowed.is_zero() || size > LARGEST {
            return;
        }
        inner.lists.retain(|_, other| other.until > Instant::now());
        while inner.lists.values().map(|l| l.size).sum::<usize>() + size > LISTS {
            let next = inner.lists.iter().min_by_key(|(_, listed)| listed.until);
            let next = next.map(|(key, _)| key.clone()).expect("it is not empty");
            inner.lists.remove(&next);
        }
        inner.lists.insert(
            key.clone(),
            Listed {
                catalog,
                until: Instant::now() + allowed,
                size,
            },
        );
    }
    pub fn forget_list(&self, key: &Key) {
        self.inner().lists.remove(key);
    }
    fn close_for(&self, app: &App, id: &str) {
        let mut inner = self.inner();
        inner.closings += 1;
        let ended = inner.remove(|key| key.belongs_to(id));
        inner.lists.retain(|key, _| !key.belongs_to(id));
        drop(inner);
        close(app, ended);
    }
    fn sweep(&self, app: &App) {
        let mut inner = self.inner();
        let mut ended = Vec::new();
        for waiting in inner.waiting.values_mut() {
            let (over, good) = std::mem::take(waiting).into_iter().partition(Waiting::over);
            *waiting = good;
            ended.extend(Vec::into_iter(over).map(|w| w.session));
        }
        inner.waiting.retain(|_, waiting| !waiting.is_empty());
        inner.lists.retain(|_, list| list.until > Instant::now());
        inner.older.retain(|_, since| since.elapsed() < OLDER);
        drop(inner);
        close(app, ended);
    }
}
impl Inner {
    fn remove(&mut self, which: impl Fn(&Key) -> bool) -> Vec<McpSession> {
        let keys: HashSet<Key> = self.waiting.keys().filter(|k| which(k)).cloned().collect();
        let gone = keys.iter().filter_map(|key| self.waiting.remove(key));
        gone.flatten().map(|waiting| waiting.session).collect()
    }
}
/// Say goodbye to the servers, while nobody waits for it.
pub fn close(app: &App, sessions: Vec<McpSession>) {
    for mut session in sessions {
        app.tasks.spawn(async move { session.close().await });
    }
}
/// A right, a sign-in or the settings changed: close what belongs to this connection or
/// account, in every copy.
pub fn close_for(app: &App, id: &str) {
    app.sessions.close_for(app, id);
    app.copies.say(&format!("{CLOSE}{id}"));
}
/// Close what is over, and what other copies say.
pub async fn worker(app: App) {
    let mut heard = app.copies.listen();
    let mut interval = tokio::time::interval(Duration::from_secs(30));
    loop {
        tokio::select! {
            _ = app.stopping.cancelled() => break,
            _ = interval.tick() => app.sessions.sweep(&app),
            message = heard.recv() => {
                if let Ok(message) = message && let Some(id) = message.strip_prefix(CLOSE) {
                    app.sessions.close_for(&app, id);
                }
            }
        }
    }
    let ended = app.sessions.inner().remove(|_| true);
    close(&app, ended);
}
/// The result of `tools/list` for all the tools in `catalog`.
pub fn as_result(catalog: &Catalog) -> Value {
    serde_json::json!({"tools":catalog.tools})
}

#[cfg(test)]
mod tests {
    use crate::test_support::{Fixture, fixture_with};
    use axum::{
        Json, Router,
        extract::State,
        http::{HeaderMap, StatusCode},
        response::{IntoResponse, Response},
        routing::post,
    };
    use serde_json::{Value, json};
    use std::sync::{
        Arc, Mutex,
        atomic::{AtomicUsize, Ordering},
    };
    use tokio::sync::Notify;

    /// What the provider got: the method, the tool, the session and the credential.
    #[derive(Clone, Debug, PartialEq)]
    struct Got {
        method: String,
        tool: String,
        by: String,
        session: String,
        credential: String,
    }
    #[derive(Default)]
    struct Provider {
        got: Mutex<Vec<Got>>,
        opened: AtomicUsize,
        /// How it answers sessions it no longer knows, and which these are.
        expired: Mutex<(u16, Vec<String>)>,
        /// The input every tool requires.
        requires: Mutex<Option<&'static str>>,
        refuses: Mutex<Option<StatusCode>>,
        started: Notify,
        go_on: Notify,
        connections: AtomicUsize,
        cut: Notify,
    }
    async fn provider(
        State(p): State<Arc<Provider>>,
        headers: HeaderMap,
        Json(v): Json<Value>,
    ) -> Response {
        let header = |name: &str| {
            let value = headers.get(name).and_then(|v| v.to_str().ok());
            value.unwrap_or_default().to_owned()
        };
        let method = v["method"].as_str().unwrap().to_owned();
        let session = header("mcp-session-id");
        let text = |v: &Value| v.as_str().unwrap_or_default().to_owned();
        let tool = text(&v["params"]["name"]);
        let (status, expired) = p.expired.lock().unwrap().clone();
        if expired.contains(&session) {
            let error = json!({"jsonrpc":"2.0","id":"server-error","error":{"code":-32000,"message":"No valid session"}});
            return (StatusCode::from_u16(status).unwrap(), Json(error)).into_response();
        }
        if let Some(status) = *p.refuses.lock().unwrap() {
            return status.into_response();
        }
        if method == "server/discover" {
            return StatusCode::BAD_REQUEST.into_response();
        }
        p.got.lock().unwrap().push(Got {
            method: method.clone(),
            tool: tool.clone(),
            by: text(&v["params"]["arguments"]["by"]),
            session,
            credential: header("authorization"),
        });
        let reply = |result: Value| Json(json!({"jsonrpc":"2.0","id":v["id"],"result":result}));
        match method.as_str() {
            "initialize" => {
                let id = format!("s{}", p.opened.fetch_add(1, Ordering::SeqCst));
                let result = json!({"protocolVersion":"2025-11-25","capabilities":{"tools":{}},"serverInfo":{"name":"p","version":"1"}});
                ([("mcp-session-id", id)], reply(result)).into_response()
            }
            "tools/list" => {
                let mut schema = json!({"type":"object"});
                if let Some(field) = *p.requires.lock().unwrap() {
                    schema["required"] = json!([field]);
                }
                let tools = ["echo", "slow", "lose"];
                reply(json!({"tools":tools.map(|name| json!({"name":name,"inputSchema":schema}))}))
                    .into_response()
            }
            "tools/call" if tool == "lose" => {
                p.cut.notify_waiters();
                std::future::pending().await
            }
            "tools/call" => {
                if tool == "slow" {
                    p.started.notify_one();
                    p.go_on.notified().await;
                }
                reply(json!({"content":[{"type":"text","text":"done"}]})).into_response()
            }
            _ => StatusCode::ACCEPTED.into_response(),
        }
    }
    struct World {
        f: Arc<Fixture>,
        p: Arc<Provider>,
        url: String,
    }
    impl World {
        async fn new() -> Self {
            let p = Arc::new(Provider::default());
            let router = Router::new()
                .route("/mcp", post(provider))
                .with_state(p.clone());
            let inside = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let target = inside.local_addr().unwrap();
            tokio::spawn(async move { axum::serve(inside, router).await.unwrap() });
            // In front of it, something that counts connections and can cut them.
            let outside = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let origin = format!("http://{}", outside.local_addr().unwrap());
            let counting = p.clone();
            tokio::spawn(async move {
                loop {
                    let (mut near, _) = outside.accept().await.unwrap();
                    counting.connections.fetch_add(1, Ordering::SeqCst);
                    let p = counting.clone();
                    tokio::spawn(async move {
                        let mut far = tokio::net::TcpStream::connect(target).await.unwrap();
                        tokio::select! {
                            _ = tokio::io::copy_bidirectional(&mut near, &mut far) => {}
                            _ = p.cut.notified() => {}
                        }
                    });
                }
            });
            let allowed = origin.clone();
            let f = fixture_with(|c| {
                c.upstream_origins.insert(allowed);
            })
            .await;
            f.carbon("Ada", "c:ada");
            f.silicon("Scout", "si:scout", "Ada");
            f.auth("Ada").await;
            f.auth("Scout").await;
            Self {
                f: Arc::new(f),
                p,
                url: format!("{origin}/mcp"),
            }
        }
        /// A connection of Ada's that Scout may use too, with each one's sign-in.
        async fn connect(&self, name: &str, auth_mode: &str, who: &[(&str, &str)]) -> String {
            let input = json!({"name":name,"transport":"http","url":self.url,"auth_mode":auth_mode,"visibility":"circle"});
            let (status, body) = self
                .f
                .as_("Ada", "POST", "/api/v1/connections", Some(input))
                .await;
            assert_eq!(status, StatusCode::OK, "{body}");
            let id = body["data"]["id"].as_str().unwrap().to_owned();
            for (who, secret) in who {
                self.sign_in(&id, who, secret).await;
            }
            self.p.got.lock().unwrap().clear();
            id
        }
        async fn sign_in(&self, id: &str, who: &str, secret: &str) {
            let path = format!("/api/v1/connections/{id}/account");
            let input = json!({"kind":"bearer","secret":secret});
            let (status, body) = self.f.as_(who, "POST", &path, Some(input)).await;
            assert_eq!(status, StatusCode::OK, "{body}");
        }
        async fn call(&self, id: &str, who: &str, tool: &str) -> (StatusCode, Value) {
            let path = format!("/api/v1/connections/{id}/mcp");
            let input =
                json!({"method":"tools/call","params":{"name":tool,"arguments":{"by":who}}});
            self.f.as_(who, "POST", &path, Some(input)).await
        }
        async fn works(&self, id: &str, who: &str) {
            let (status, body) = self.call(id, who, "echo").await;
            assert_eq!(status, StatusCode::OK, "{body}");
        }
        /// What the provider got since the last time.
        fn got(&self) -> Vec<Got> {
            std::mem::take(&mut *self.p.got.lock().unwrap())
        }
        fn methods(&self) -> Vec<String> {
            self.got().into_iter().map(|got| got.method).collect()
        }
        /// The session of the last call.
        fn session(&self) -> String {
            let got = self.got();
            let call = got.iter().rfind(|got| got.method == "tools/call");
            call.unwrap().session.clone()
        }
    }
    const FIRST: [&str; 4] = [
        "initialize",
        "notifications/initialized",
        "tools/list",
        "tools/call",
    ];

    #[tokio::test]
    async fn the_next_call_is_one_request_on_the_same_connection() {
        let w = World::new().await;
        let id = w.connect("mail", "none", &[]).await;
        w.works(&id, "Ada").await;
        assert_eq!(w.methods(), FIRST);
        let connections = w.p.connections.load(Ordering::SeqCst);
        for _ in 0..3 {
            w.works(&id, "Ada").await;
        }
        assert_eq!(w.methods(), ["tools/call"; 3]);
        assert_eq!(w.p.connections.load(Ordering::SeqCst), connections);
        // The remembered tools answer a question for them too.
        let path = format!("/api/v1/connections/{id}/mcp");
        let list = Some(json!({"method":"tools/list"}));
        let (status, body) = w.f.as_("Ada", "POST", &path, list).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        let tools = body["data"]["result"]["tools"].as_array().unwrap();
        assert_eq!(tools.len(), 3);
        assert_eq!(tools[0]["enabled"], true);
        assert!(w.got().is_empty());
    }

    #[tokio::test]
    async fn a_session_has_one_caller_one_connection_and_one_provider_account() {
        let w = World::new().await;
        let shared = w.connect("shared", "shared", &[("Ada", "of-ada")]).await;
        let own = w
            .connect("own", "per-user", &[("Ada", "of-ada"), ("Scout", "scouts")])
            .await;
        let open = w.connect("open", "none", &[]).await;
        let mut calls = tokio::task::JoinSet::new();
        let w = Arc::new(w);
        for _ in 0..4 {
            for id in [&shared, &own, &open] {
                for who in ["Ada", "Scout"] {
                    let (w, id) = (w.clone(), id.clone());
                    calls.spawn(async move { w.works(&id, who).await });
                }
            }
            while let Some(done) = calls.join_next().await {
                done.unwrap();
            }
        }
        let got = w.got();
        let calls: Vec<_> = got.iter().filter(|g| g.method == "tools/call").collect();
        assert_eq!(calls.len(), 24);
        let mut sessions = std::collections::BTreeMap::new();
        for call in &calls {
            let user = (call.by.clone(), call.credential.clone());
            let first = sessions.entry(call.session.clone()).or_insert(user.clone());
            assert_eq!(*first, user, "{call:?}");
            let its = match call.by.as_str() {
                "Ada" => ["", "Bearer of-ada"],
                _ => ["", "Bearer scouts"],
            };
            // Ada's account answers for Scout only where it is shared.
            assert!(its.contains(&&*call.credential) || call.credential == "Bearer of-ada");
        }
        // Three connections and two callers.
        assert_eq!(sessions.len(), 6);
    }

    #[tokio::test]
    async fn another_sign_in_or_version_never_uses_the_old_session() {
        let w = World::new().await;
        let id = w.connect("mail", "per-user", &[("Ada", "first")]).await;
        w.works(&id, "Ada").await;
        let old = w.session();
        w.sign_in(&id, "Ada", "second").await;
        w.got();
        w.works(&id, "Ada").await;
        let got = w.got();
        assert!(got.iter().all(|g| g.credential == "Bearer second"));
        assert!(got.iter().all(|g| g.session != old), "{got:?}");
        assert_eq!(got.iter().filter(|g| g.method == "tools/list").count(), 1);
        // A tool that was switched off does not run, however open the session is.
        let path = format!("/api/v1/connections/{id}/policies");
        let off = json!({"tool":"echo","enabled":false,"account":null});
        let (status, body) = w.f.as_("Ada", "PUT", &path, Some(off)).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(w.call(&id, "Ada", "echo").await.0, StatusCode::FORBIDDEN);
        assert!(w.got().is_empty());
    }

    #[tokio::test]
    async fn a_change_during_a_call_ends_its_session() {
        let w = Arc::new(World::new().await);
        let id = w.connect("mail", "per-user", &[("Ada", "first")]).await;
        let (running, its) = (w.clone(), id.clone());
        let call = tokio::spawn(async move { running.call(&its, "Ada", "slow").await });
        w.p.started.notified().await;
        let old = w.session();
        let path = format!("/api/v1/connections/{id}/account");
        let (status, body) = w.f.as_("Ada", "DELETE", &path, None).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        w.p.go_on.notify_one();
        let (status, body) = call.await.unwrap();
        assert_ne!(status, StatusCode::OK, "{body}");
        // The very same credential again is still a new sign-in.
        w.sign_in(&id, "Ada", "first").await;
        w.works(&id, "Ada").await;
        assert_ne!(w.session(), old);
    }

    #[tokio::test]
    async fn a_session_the_provider_ended_is_opened_anew_and_the_tool_runs_once() {
        for status in [404, 400] {
            let w = World::new().await;
            let id = w.connect("mail", "none", &[]).await;
            w.works(&id, "Ada").await;
            let old = w.session();
            *w.p.expired.lock().unwrap() = (status, vec![old.clone()]);
            w.works(&id, "Ada").await;
            let got = w.got();
            let calls: Vec<_> = got.iter().filter(|g| g.method == "tools/call").collect();
            assert_eq!(calls.len(), 1, "{status}: {got:?}");
            assert_ne!(calls[0].session, old);
        }
    }

    #[tokio::test]
    async fn a_call_whose_answer_was_lost_is_not_sent_again() {
        let w = World::new().await;
        let id = w.connect("mail", "none", &[]).await;
        w.works(&id, "Ada").await;
        w.got();
        let (_, body) = w.call(&id, "Ada", "lose").await;
        assert_eq!(body["error"]["outcome_unknown"], true, "{body}");
        assert_eq!(w.methods(), ["tools/call"]);
        // Its session is not used again either.
        w.works(&id, "Ada").await;
        assert_eq!(w.methods()[0], "initialize");
    }

    #[tokio::test]
    async fn a_quiet_connection_that_the_provider_closed_harms_no_call() {
        let w = World::new().await;
        let id = w.connect("mail", "none", &[]).await;
        w.works(&id, "Ada").await;
        w.got();
        let connections = w.p.connections.load(Ordering::SeqCst);
        w.p.cut.notify_waiters();
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
        w.works(&id, "Ada").await;
        assert_eq!(w.methods(), ["tools/call"]);
        assert_eq!(w.p.connections.load(Ordering::SeqCst), connections + 1);
    }

    #[tokio::test]
    async fn a_refused_call_did_not_run() {
        let w = World::new().await;
        let id = w.connect("mail", "none", &[]).await;
        w.works(&id, "Ada").await;
        *w.p.refuses.lock().unwrap() = Some(StatusCode::UNAUTHORIZED);
        let (_, body) = w.call(&id, "Ada", "echo").await;
        assert_eq!(body["error"]["code"], "provider_authentication_required");
        assert_eq!(body["error"]["outcome_unknown"], false);
    }

    #[tokio::test]
    async fn remembered_tools_that_changed_are_read_again() {
        let w = World::new().await;
        *w.p.requires.lock().unwrap() = Some("old");
        let id = w.connect("mail", "none", &[]).await;
        let (_, body) = w.call(&id, "Ada", "echo").await;
        assert_eq!(body["error"]["code"], "invalid_arguments", "{body}");
        *w.p.requires.lock().unwrap() = Some("by");
        w.got();
        w.works(&id, "Ada").await;
        assert_eq!(w.methods(), ["tools/list", "tools/call"]);
    }
}
