//! Two copies of this program on one PostgreSQL database. Each test empties the private
//! `connect` schema of the disposable `*_test` database in CONNECT_TEST_DATABASE_URL:
//! `cargo test -p silicon-connect-server postgres_ -- --ignored`
use crate::{
    calls,
    execution::{CallRecord, InvocationData},
    state::{App, Config, now},
    store::ENV,
    test_support::{Fixture, call_on, connection, fixture_with},
};
use axum::{Json, Router, http::StatusCode, response::IntoResponse, routing::post};
use serde_json::{Value, json};
use std::{
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
    time::Duration,
};
use tokio::sync::{MutexGuard, Notify};

static ALONE: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
pub async fn alone() -> MutexGuard<'static, ()> {
    ALONE.lock().await
}
pub fn blocking_alone() -> MutexGuard<'static, ()> {
    ALONE.blocking_lock()
}
pub fn database() -> String {
    let url = std::env::var("CONNECT_TEST_DATABASE_URL").expect("set disposable PostgreSQL URL");
    let config: postgres::Config = url.parse().unwrap();
    assert!(
        config.get_dbname().is_some_and(|n| n.ends_with("_test")),
        "test refuses a database whose name does not end in _test"
    );
    url
}
/// What a test waits for. If it never comes, the test fails instead of hanging.
pub async fn soon<T>(what: &str, wait: impl Future<Output = T>) -> T {
    match tokio::time::timeout(Duration::from_secs(30), wait).await {
        Ok(found) => found,
        Err(_) => panic!("{what}: not within 30 seconds"),
    }
}
/// Run SQL on a connection of its own, on a thread outside the runtime.
pub fn control(sql: &str) {
    let (url, sql) = (database(), sql.to_owned());
    std::thread::spawn(move || {
        crate::database::postgres_client(&url)
            .unwrap()
            .batch_execute(&format!("SET statement_timeout='20s'; {sql}"))
            .unwrap();
    })
    .join()
    .unwrap();
}
/// End every other connection to the database, as a restart of it does.
pub fn cut_connections() {
    control(
        "SELECT pg_terminate_backend(pid) FROM pg_stat_activity WHERE datname=current_database() AND pid<>pg_backend_pid()",
    );
}
pub fn on_postgres(config: &mut Config) {
    control("DROP SCHEMA IF EXISTS connect CASCADE");
    config.database_url = Some(database());
    config.master_key = Some([39; 32]);
    App::migrate(config.clone()).unwrap();
}

struct Copies {
    f: Fixture,
    one: App,
    two: App,
    _alone: MutexGuard<'static, ()>,
}
async fn copies(change: impl FnOnce(&mut Config)) -> Copies {
    let alone = alone().await;
    let f = fixture_with(|config| {
        change(config);
        on_postgres(config);
    })
    .await;
    f.carbon("Ada", "c:ada");
    f.silicon("Scout", "si:scout", "Ada");
    Copies {
        one: f.app.clone(),
        two: App::new((*f.app.config).clone()).unwrap(),
        f,
        _alone: alone,
    }
}
impl Copies {
    async fn ask(
        &self,
        app: &App,
        who: &str,
        method: &str,
        path: &str,
        body: Option<Value>,
    ) -> (StatusCode, Value) {
        call_on(app, method, path, Some(&self.f.token(who)), body).await
    }
    async fn ok(&self, app: &App, method: &str, path: &str, body: Option<Value>) -> Value {
        let (status, body) = self.ask(app, "Ada", method, path, body).await;
        assert_eq!(status, StatusCode::OK, "{method} {path} {body}");
        body["data"].clone()
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "requires CONNECT_TEST_DATABASE_URL pointing to a disposable *_test database"]
async fn postgres_copies_lose_no_write() {
    let c = copies(|_| {}).await;
    let (one, two) = (&c.one, &c.two);
    let body = Some(connection("shared", "none", "circle"));
    let made = c.ok(one, "POST", "/api/v1/connections", body).await;
    let path = format!("/api/v1/connections/{}", made["id"].as_str().unwrap());
    assert_eq!(c.ok(two, "GET", &path, None).await["name"], "shared");

    // Many changes of one record, and records that only one copy may create.
    one.store
        .put("counter", "x", ENV, "o", "o", None, &json!(0), None)
        .unwrap();
    let created = AtomicUsize::new(0);
    std::thread::scope(|threads| {
        for worker in 0..8 {
            let (app, created) = (if worker % 2 == 0 { one } else { two }, &created);
            threads.spawn(move || {
                for turn in 0..50 {
                    app.store
                        .update::<i64>("counter", "x", |n| {
                            *n += 1;
                            true
                        })
                        .unwrap();
                    let first = app.store.put(
                        "only",
                        &turn.to_string(),
                        ENV,
                        "o",
                        "o",
                        None,
                        &json!(worker),
                        Some(0),
                    );
                    created.fetch_add(usize::from(first.is_ok()), Ordering::SeqCst);
                    app.store
                        .create_public("report", ENV, "o", "o", None, None, |id| json!(id))
                        .unwrap();
                }
            });
        }
    });
    assert_eq!(one.store.get::<i64>("counter", "x").unwrap(), Some(400));
    assert_eq!(created.load(Ordering::SeqCst), 50);
    let ids = one.store.list::<String>("report", None).unwrap();
    let different: std::collections::HashSet<_> = ids.iter().collect();
    assert_eq!((ids.len(), different.len()), (400, 400));

    // Limits and timed work count for both together.
    // The names are the test's own: requests above already count as "lookups".
    let turns = |f: &dyn Fn(&App) -> bool| (0..30).filter(|i| f([one, two][i % 2])).count();
    assert_eq!(
        turns(&|app| app.store.within_limit("ours", 10).unwrap()),
        10
    );
    assert_eq!(turns(&|app| app.store.claim("sweep", 60).unwrap()), 1);
    // An id that moved to another account is not answered from memory anywhere.
    tokio::time::sleep(Duration::from_millis(300)).await;
    let before = one.copies.ids_version().unwrap();
    two.accounts.forget_resolutions().unwrap();
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(one.copies.ids_version().unwrap() > before);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "requires CONNECT_TEST_DATABASE_URL pointing to a disposable *_test database"]
async fn postgres_copies_share_locks_and_survive_a_lost_database() {
    let c = copies(|_| {}).await;
    let busy = Arc::new(AtomicBool::new(false));
    let contend = || {
        (0..20)
            .map(|i| {
                let app = [&c.one, &c.two][i % 2].clone();
                let busy = busy.clone();
                tokio::spawn(async move {
                    let _guard = app.lock("one at a time").await.unwrap();
                    assert!(!busy.swap(true, Ordering::SeqCst), "two at once");
                    tokio::time::sleep(Duration::from_millis(5)).await;
                    busy.store(false, Ordering::SeqCst);
                })
            })
            .collect::<Vec<_>>()
    };
    for task in contend() {
        soon("the lock", task).await.unwrap();
    }
    // Somebody who stops waiting leaves no lock behind.
    let held = c.one.lock("given up").await.unwrap();
    let app = c.two.clone();
    let waiting = tokio::spawn(async move { app.lock("given up").await.map(|_| ()) });
    tokio::time::sleep(Duration::from_millis(100)).await;
    waiting.abort();
    drop(held);
    tokio::time::timeout(Duration::from_secs(2), c.one.lock("given up"))
        .await
        .unwrap()
        .unwrap();

    // A transaction whose connection is lost halfway changes nothing.
    let lost = c.one.store.transaction(|tx| {
        tx.insert("request", "first", "o", "o", &json!({}))?;
        cut_connections();
        tx.insert("request", "second", "o", "o", &json!({}))
    });
    assert!(lost.is_err());
    // Both copies go on by themselves.
    for app in [&c.one, &c.two] {
        app.store.health().unwrap();
        for id in ["first", "second"] {
            assert_eq!(app.store.get::<Value>("request", id).unwrap(), None);
        }
    }
    for task in contend() {
        soon("the lock", task).await.unwrap();
    }
}

/// An MCP that starts `tools/list` and never ends it, and hears when it is cancelled.
#[derive(Default)]
struct Slow {
    started: Notify,
    methods: Mutex<Vec<String>>,
}
async fn slow_mcp() -> (Arc<Slow>, String) {
    let slow = Arc::new(Slow::default());
    let state = slow.clone();
    let router = Router::new().route(
        "/mcp",
        post(move |Json(v): Json<Value>| async move {
            let method = v["method"].as_str().unwrap_or_default().to_owned();
            state.methods.lock().unwrap().push(method.clone());
            match method.as_str() {
                "initialize" => Json(json!({"jsonrpc":"2.0","id":v["id"],"result":{"protocolVersion":v["params"]["protocolVersion"],"capabilities":{"tools":{}},"serverInfo":{"name":"slow","version":"1"}}})).into_response(),
                "tools/list" => {
                    state.started.notify_one();
                    std::future::pending().await
                }
                _ if method.starts_with("notifications/") => StatusCode::ACCEPTED.into_response(),
                // An MCP that does not know `server/discover`: the client goes on with `initialize`.
                _ => StatusCode::BAD_REQUEST.into_response(),
            }
        }),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    (slow, origin)
}
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "requires CONNECT_TEST_DATABASE_URL pointing to a disposable *_test database"]
async fn postgres_copies_end_each_others_calls() {
    let (slow, origin) = slow_mcp().await;
    let allowed = origin.clone();
    let c = copies(|config| {
        config.upstream_origins.insert(allowed);
    })
    .await;
    let mut body = connection("slow", "none", "circle");
    body["url"] = json!(format!("{origin}/mcp"));
    let made = c
        .ok(&c.one, "POST", "/api/v1/connections", Some(body))
        .await;
    let path = format!("/api/v1/connections/{}/mcp", made["id"].as_str().unwrap());
    let start = || {
        let (app, path, token) = (c.one.clone(), path.clone(), c.f.token("Ada"));
        tokio::spawn(async move {
            let body = Some(json!({"method":"tools/list","timeout_ms":60000}));
            call_on(&app, "POST", &path, Some(&token), body).await
        })
    };
    // Cancelled on the other copy.
    let call = start();
    soon("the MCP is called", slow.started.notified()).await;
    let running = c.ok(&c.two, "GET", "/api/v1/calls", None).await;
    assert_eq!(running[0]["status"], "running");
    let cancel = format!(
        "/api/v1/calls/{}/cancel",
        running[0]["id"].as_str().unwrap()
    );
    let began = std::time::Instant::now();
    c.ok(&c.two, "POST", &cancel, None).await;
    let (status, body) = soon("the call ends", call).await.unwrap();
    assert_eq!(status, StatusCode::BAD_GATEWAY);
    assert_eq!(body["error"]["code"], "cancelled");
    assert_eq!(body["error"]["outcome_unknown"], true);
    assert!(began.elapsed() < Duration::from_secs(3));
    c.one.tasks.close();
    soon("the provider is told", c.one.tasks.wait()).await;
    let methods = slow.methods.lock().unwrap().clone();
    assert!(
        methods.iter().any(|m| m == "notifications/cancelled"),
        "{methods:?}"
    );

    // Still running when its copy has to end.
    let call = start();
    soon("the MCP is called", slow.started.notified()).await;
    calls::end_own(&c.two).unwrap();
    assert_eq!(calls::pending(&c.two, None).unwrap().len(), 1);
    calls::end_own(&c.one).unwrap();
    let (_, body) = soon("the call ends", call).await.unwrap();
    assert_eq!(body["error"]["code"], "service_restarted");
    assert_eq!(body["error"]["outcome_unknown"], true);
    assert!(calls::pending(&c.two, None).unwrap().is_empty());
}

fn stored(id: &str, status: &str) -> CallRecord {
    CallRecord {
        invocation: InvocationData {
            id: id.into(),
            status: status.into(),
            created_at: now(),
            ..Default::default()
        },
        caller_uuid: "Ada".into(),
        ..Default::default()
    }
}
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "requires CONNECT_TEST_DATABASE_URL pointing to a disposable *_test database"]
async fn postgres_calls_of_a_copy_that_is_gone_end() {
    let c = copies(|_| {}).await;
    // One from the time before `pending_calls`.
    let old = stored("old", "running");
    c.one
        .store
        .put("call", "old", ENV, "Ada", "Ada", None, &old, None)
        .unwrap();
    let asked = stored("asked", "awaiting_confirmation");
    c.one
        .store
        .put("call", "asked", ENV, "Ada", "Ada", None, &asked, None)
        .unwrap();
    App::migrate((*c.one.config).clone()).unwrap();
    calls::save(&c.one, &stored("mine", "running")).unwrap();
    calls::save(&c.two, &stored("gone", "running")).unwrap();
    calls::save(&c.two, &stored("never sent", "queued")).unwrap();
    let status = |id: &str| {
        let r = c.two.store.get::<CallRecord>("call", id).unwrap().unwrap();
        r.invocation.status
    };
    calls::end_abandoned(&c.one).unwrap();
    assert_eq!(status("old"), "unknown");
    assert_eq!(status("gone"), "running");

    // Time passes. The second copy says it is alive, and then it does not any more.
    let later = "UPDATE connect.pending_calls SET alive_until=0";
    control(later);
    calls::keep_alive(&c.two).unwrap();
    calls::end_abandoned(&c.one).unwrap();
    assert_eq!(status("gone"), "running");
    control(later);
    calls::end_abandoned(&c.one).unwrap();
    assert_eq!(status("gone"), "unknown");
    assert_eq!(status("never sent"), "failed");
    assert_eq!(status("mine"), "running");
    assert_eq!(status("asked"), "awaiting_confirmation");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "requires CONNECT_TEST_DATABASE_URL pointing to a disposable *_test database"]
async fn postgres_copies_hand_out_a_host_job_and_a_download_once() {
    let c = copies(|_| {}).await;
    let host = c
        .ok(
            &c.one,
            "POST",
            "/api/v1/hosts",
            Some(json!({"name":"desk"})),
        )
        .await;
    let token = host["host_token"].as_str().unwrap().to_owned();
    let host = host["host"]["id"].as_str().unwrap().to_owned();
    let made = c
        .ok(
            &c.one,
            "POST",
            "/api/v1/connections",
            Some(json!({"name":"local","transport":"http","url":"http://127.0.0.1:3845/mcp","host_id":host,"auth_mode":"none","visibility":"circle"})),
        )
        .await;
    let id = made["id"].as_str().unwrap().to_owned();
    let poll = |app: &App| {
        let (app, token) = (app.clone(), token.clone());
        let path = format!("/api/v1/hosts/{host}/poll");
        let body = Some(json!({"registered_connections":[id],"capabilities":{}}));
        tokio::spawn(async move { call_on(&app, "POST", &path, Some(&token), body).await })
    };
    let mut polls = [poll(&c.one), poll(&c.two)];
    let registered = || {
        let host = c.two.store.get::<crate::hosts::HostRecord>("host", &host);
        host.unwrap().unwrap().registered.contains(&id)
    };
    soon("the host is registered", async {
        while !registered() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await;
    let call = {
        let (app, token) = (c.one.clone(), c.f.token("Ada"));
        let path = format!("/api/v1/connections/{id}/mcp");
        let body = Some(
            json!({"method":"tools/call","params":{"name":"echo","arguments":{}},"timeout_ms":20000}),
        );
        tokio::spawn(async move { call_on(&app, "POST", &path, Some(&token), body).await })
    };
    let [first, second] = &mut polls;
    let ((_, reply), left) = tokio::select! {
        reply = &mut *first => (reply.unwrap(), second),
        reply = &mut *second => (reply.unwrap(), first),
    };
    let job = reply["data"]["jobs"][0]["id"].as_str().unwrap().to_owned();
    assert!(
        tokio::time::timeout(Duration::from_secs(1), &mut *left)
            .await
            .is_err(),
        "the job went out twice"
    );
    // The result arrives at the copy that did not take the call.
    let (status, _) = call_on(
        &c.two,
        "POST",
        &format!("/api/v1/hosts/{host}/jobs/{job}/result"),
        Some(&token),
        Some(json!({"result":{"content":[{"type":"text","text":"made up"}]},"error":null})),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let (status, body) = soon("the call ends", call).await.unwrap();
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["data"]["call_id"], job.as_str());
    left.abort();
    // A copy that stops lets the daemon go at once.
    let waiting = poll(&c.two);
    tokio::time::sleep(Duration::from_millis(300)).await;
    c.two.stopping.cancel();
    let reply = tokio::time::timeout(Duration::from_secs(1), waiting).await;
    let (status, body) = reply.unwrap().unwrap();
    assert_eq!(
        (status, &body["data"]["jobs"]),
        (StatusCode::OK, &json!([]))
    );
    assert_eq!(
        call_on(&c.two, "GET", "/readyz", None, None).await.0,
        StatusCode::SERVICE_UNAVAILABLE
    );
    assert_eq!(
        call_on(&c.one, "GET", "/readyz", None, None).await.0,
        StatusCode::OK
    );

    // A download link of the first copy works once, on whichever copy is asked.
    let ticket = c
        .ok(
            &c.one,
            "POST",
            &format!("/api/v1/calls/{job}/assets/0/ticket"),
            None,
        )
        .await;
    let link = ticket["url"].as_str().unwrap();
    let path = &link[link.find("/api/").unwrap()..];
    let (a, b) = tokio::join!(
        call_on(&c.two, "GET", path, None, None),
        call_on(&c.one, "GET", path, None, None)
    );
    let mut statuses = [a.0, b.0];
    statuses.sort();
    assert_eq!(statuses, [StatusCode::OK, StatusCode::NOT_FOUND]);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "requires CONNECT_TEST_DATABASE_URL pointing to a disposable *_test database"]
async fn postgres_copies_send_each_ting_and_report_once() {
    let mails = Arc::new(AtomicUsize::new(0));
    let count = mails.clone();
    let router = Router::new().route(
        "/email",
        post(async move || {
            count.fetch_add(1, Ordering::SeqCst);
            tokio::time::sleep(Duration::from_millis(50)).await;
            Json(json!({"ErrorCode":0}))
        }),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let endpoint = format!("http://{}/email", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    let c = copies(|config| config.postmark_token = Some("made-up".into())).await;
    for i in 0..5 {
        let body = connection(&format!("shared-{i}"), "none", "");
        let made = c
            .ok(&c.one, "POST", "/api/v1/connections", Some(body))
            .await;
        let access = format!(
            "/api/v1/connections/{}/access",
            made["id"].as_str().unwrap()
        );
        c.ok(&c.one, "POST", &access, Some(json!({"account":"si:scout"})))
            .await;
        let report = Some(json!({"message":format!("made-up problem {i}")}));
        c.ok(&c.two, "POST", "/api/v1/reports", report).await;
    }
    let http = reqwest::Client::new();
    let (a, b, d, e) = tokio::join!(
        crate::ting::deliver_due(&c.one),
        crate::ting::deliver_due(&c.two),
        crate::operations::deliver_pending(&c.one, &http, &endpoint),
        crate::operations::deliver_pending(&c.two, &http, &endpoint),
    );
    for result in [a, b, d, e] {
        result.unwrap();
    }
    let sent = c.f.stub.tings.lock().unwrap().clone();
    let keys: std::collections::HashSet<_> =
        sent.iter().map(|ting| ting["key"].to_string()).collect();
    assert_eq!((sent.len(), keys.len()), (5, 5));
    assert_eq!(mails.load(Ordering::SeqCst), 5);
}
