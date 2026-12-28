mod accounts;
mod accounts_webhook;
mod allowances;
mod assets;
mod auth;
mod calls;
mod confirmations;
mod connections;
mod copies;
#[cfg(test)]
mod copies_tests;
mod database;
mod directory;
mod error;
mod execution;
mod hosts;
mod identity_store;
#[cfg(test)]
mod interface_tests;
mod move_data;
mod oauth;
mod operations;
mod organizations;
mod people;
mod postgres_store;
mod public_ids;
mod requests;
mod services;
mod short_lived;
mod state;
mod store;
#[cfg(test)]
mod test_support;
mod ting;
use axum::{
    Json, Router,
    extract::{DefaultBodyLimit, State},
    http::{HeaderValue, Method, StatusCode, header},
    middleware,
    routing::{delete, get, post},
};
use clap::{Parser, Subcommand};
use serde_json::{Value, json};
use state::{App, Config};
use std::{
    collections::BTreeMap,
    process::Command,
    sync::atomic::{AtomicU64, Ordering},
    sync::{Mutex, OnceLock},
    time::{Duration, Instant},
};

const REPOSITORY: &str = "https://github.com/teamofsilicons/silicon-connect";

/// Silicon Connect service: the API behind the silicon-connect CLI, the Rust package and the website.
#[derive(Parser)]
#[command(name = "silicon-connect-server", version)]
struct Cli {
    #[command(subcommand)]
    command: Option<Command>,
}
#[derive(Subcommand)]
enum Command {
    /// Serve the API (the default when no command is given).
    Serve,
    /// Prepare the PostgreSQL database in DATABASE_URL for this version, before `serve`.
    Migrate,
    /// Copy this service's SQLite database into the PostgreSQL database in DATABASE_URL.
    MoveData(move_data::Options),
}

async fn discovery(State(app): State<App>) -> Json<Value> {
    Json(json!({"data": silicon_connect_core::Discovery {
        app_id: app.config.app_id.clone(),
        accounts_url: app.accounts.issuer().await.unwrap_or_default().into(),
        client_id: app.config.app_id.clone(),
        backend_url: app.config.public_url.clone(),
        callback_url: format!("{}/oauth/callback", app.config.public_url),
        website_url: app.config.web_url.clone(),
        repository_url: REPOSITORY.into(),
        docs_url: format!("{}/interface-api",app.config.public_url),
        package_url: "https://github.com/teamofsilicons/silicon-connect/tree/main/crates/client".into(),
        install_url: format!("{}/apps/{}", app.config.apps_url, app.config.app_id),
        version: env!("CARGO_PKG_VERSION").into(),
    }}))
}
struct HealthMetrics {
    started: Instant,
    requests_total: AtomicU64,
    requests_by_endpoint: Mutex<BTreeMap<String, u64>>,
}

static HEALTH_METRICS: OnceLock<HealthMetrics> = OnceLock::new();

fn metrics() -> &'static HealthMetrics {
    HEALTH_METRICS.get_or_init(|| HealthMetrics {
        started: Instant::now(),
        requests_total: AtomicU64::new(0),
        requests_by_endpoint: Mutex::new(BTreeMap::new()),
    })
}

async fn count_requests(request: axum::extract::Request, next: middleware::Next) -> axum::response::Response {
    let path = request.uri().path().to_owned();
    let method = request.method().to_string();
    let endpoint = request
        .extensions()
        .get::<axum::extract::MatchedPath>()
        .map(|matched| matched.as_str().to_owned())
        .unwrap_or_else(|| path.clone());
    let response = next.run(request).await;
    if !matches!(path.as_str(), "/health" | "/healthz" | "/readyz") {
        let current = metrics();
        current.requests_total.fetch_add(1, Ordering::Relaxed);
        if let Ok(mut counts) = current.requests_by_endpoint.lock() {
            *counts.entry(format!("{method} {endpoint}")).or_default() += 1;
        }
    }
    response
}

fn proc_bytes(file: &str, key: &str) -> Option<u64> {
    std::fs::read_to_string(file)
        .ok()?
        .lines()
        .find_map(|line| {
            let (name, value) = line.split_once(':')?;
            (name.trim() == key)
                .then(|| value.split_whitespace().next()?.parse::<u64>().ok())
                .flatten()
        })
        .map(|value| value * 1024)
}

fn storage() -> (Option<u64>, Option<u64>) {
    let Ok(output) = Command::new("df").args(["-kP", "/"]).output() else {
        return (None, None);
    };
    let Some(line) = String::from_utf8_lossy(&output.stdout)
        .lines()
        .nth(1)
        .map(str::to_owned)
    else {
        return (None, None);
    };
    let fields: Vec<_> = line.split_whitespace().collect();
    if fields.len() < 3 {
        return (None, None);
    }
    (
        fields[2].parse::<u64>().ok().map(|value| value * 1024),
        fields[1].parse::<u64>().ok().map(|value| value * 1024),
    )
}

async fn health(State(app): State<App>) -> error::Result<Json<Value>> {
    app.store.health()?;
    let current = metrics();
    let (storage_used, storage_total) = storage();
    let requests_by_endpoint = current
        .requests_by_endpoint
        .lock()
        .map(|counts| counts.clone())
        .unwrap_or_default();
    Ok(Json(
        json!({
            "status":"ok",
            "service":"silicon-connect",
            "uptime_seconds":current.started.elapsed().as_secs(),
            "memory":{"used_bytes":proc_bytes("/proc/self/status", "VmRSS"),"total_bytes":proc_bytes("/proc/meminfo", "MemTotal")},
            "storage":{"used_bytes":storage_used,"total_bytes":storage_total},
            "requests_total":current.requests_total.load(Ordering::Relaxed),
            "requests_by_endpoint":requests_by_endpoint,
            "process":{"pid":std::process::id()},
            "version":env!("CARGO_PKG_VERSION"),
            "source_revision":option_env!("CONNECT_BUILD_REVISION")
        }),
    ))
}
/// The program runs. It asks nobody.
async fn alive() -> Json<Value> {
    Json(json!({"status":"ok"}))
}
/// This copy can take requests: its database answers, and it does not stop.
async fn ready(State(app): State<App>) -> (StatusCode, Json<Value>) {
    let not_yet = |status| {
        (
            StatusCode::SERVICE_UNAVAILABLE,
            Json(json!({"status":status})),
        )
    };
    if app.stopping.is_cancelled() {
        return not_yet("stopping");
    }
    let store = app.store.clone();
    let database = tokio::task::spawn_blocking(move || store.health().is_ok());
    match tokio::time::timeout(Duration::from_secs(4), database).await {
        Ok(Ok(true)) => (StatusCode::OK, Json(json!({"status":"ok"}))),
        _ => not_yet("database unavailable"),
    }
}
async fn me(State(app): State<App>, a: auth::Auth) -> error::Result<Json<Value>> {
    let custodian = match a
        .account
        .custodian_uuid
        .as_deref()
        .filter(|_| a.account.is_silicon())
    {
        Some(uuid) => {
            let mut reference = accounts::reference(&app, uuid);
            if reference.id.is_empty() {
                reference.id = a.account.custodian_id.clone().unwrap_or_default();
            }
            Some(reference)
        }
        None => None,
    };
    Ok(Json(json!({"data": silicon_connect_core::Me {
        account: a.account.reference(),
        custodian,
        expires_at: a.expires_at,
        admin: app.config.admins.contains(a.uuid()),
    }})))
}
async fn secure_headers(
    State(app): State<App>,
    request: axum::extract::Request,
    next: middleware::Next,
) -> axum::response::Response {
    use axum::response::IntoResponse;
    let api = request.uri().path().starts_with("/api/");
    let mut response = next.run(request).await;
    if api
        && response.status().is_client_error()
        && !response
            .headers()
            .get(header::CONTENT_TYPE)
            .and_then(|h| h.to_str().ok())
            .is_some_and(|v| v.starts_with("application/json"))
    {
        let status = response.status();
        response = error::Error::new(
            status.as_u16(),
            "invalid_request",
            "The request body, method or route is invalid.",
            "Use JSON with the documented API path and supported fields.",
        )
        .into_response();
    }
    let h = response.headers_mut();
    if app.stopping.is_cancelled() {
        // The caller's next request opens a new connection, to another copy.
        h.insert(header::CONNECTION, HeaderValue::from_static("close"));
    }
    h.entry(header::CACHE_CONTROL)
        .or_insert(HeaderValue::from_static("no-store"));
    h.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    h.insert(
        header::REFERRER_POLICY,
        HeaderValue::from_static("no-referrer"),
    );
    h.insert(header::X_FRAME_OPTIONS, HeaderValue::from_static("DENY"));
    if !h.contains_key(header::CONTENT_SECURITY_POLICY) {
        // JSON, two small provider-consent pages with inline styles, and downloads.
        h.insert(header::CONTENT_SECURITY_POLICY,HeaderValue::from_static("default-src 'none'; style-src 'unsafe-inline'; img-src 'self' data:; base-uri 'none'; form-action 'none'; frame-ancestors 'none'"));
    }
    response
}
/// Interfaces on other addresses call the API from the browser, with the bearer they have.
/// The API never reads a cookie, so an address by itself gives nobody anything.
async fn cross_origin(
    request: axum::extract::Request,
    next: middleware::Next,
) -> axum::response::Response {
    use axum::response::IntoResponse;
    if !request.uri().path().starts_with("/api/v1/") {
        return next.run(request).await;
    }
    let mut response = if request.method() == Method::OPTIONS {
        StatusCode::NO_CONTENT.into_response()
    } else {
        next.run(request).await
    };
    for (name, value) in [
        (header::ACCESS_CONTROL_ALLOW_ORIGIN, "*"),
        (
            header::ACCESS_CONTROL_ALLOW_METHODS,
            "GET, HEAD, POST, PUT, PATCH, DELETE, OPTIONS",
        ),
        (
            header::ACCESS_CONTROL_ALLOW_HEADERS,
            "Authorization, Content-Type, Accept, Idempotency-Key, If-Match, Range",
        ),
        (
            header::ACCESS_CONTROL_EXPOSE_HEADERS,
            "Content-Disposition, Content-Range, Retry-After",
        ),
    ] {
        response
            .headers_mut()
            .insert(name, HeaderValue::from_static(value));
    }
    response
}
async fn not_found() -> error::Error {
    error::Error::missing()
}
fn router(app: App) -> Router {
    Router::new()
        .route("/health", get(health))
        .route("/healthz", get(alive))
        .route("/readyz", get(ready))
        .route(
            "/interface-api",
            get(async || {
                (
                    [(header::CONTENT_TYPE, "text/plain; charset=utf-8")],
                    include_str!("../../../docs/API.md"),
                )
            }),
        )
        .route(
            "/openapi.yaml",
            get(async || {
                (
                    [(header::CONTENT_TYPE, "application/yaml")],
                    include_str!("../../../docs/openapi.yaml"),
                )
            }),
        )
        .route("/api/v1/discovery", get(discovery))
        .route("/api/v1/me", get(me))
        .route("/api/v1/organizations", get(organizations::get))
        .route("/api/v1/organizations/{org}", get(organizations::show))
        .route("/api/v1/catalog", get(directory::catalog))
        .route("/api/v1/catalog/{entry}", get(directory::catalog_entry))
        .route("/api/v1/reviews", get(directory::reviews))
        .route("/api/v1/access", get(connections::access_overview))
        .route("/api/v1/services", get(services::list))
        .route("/api/v1/services/{service}", get(services::get))
        .route(
            "/api/v1/services/{service}/connect",
            post(services::connect),
        )
        .route("/api/v1/services/{service}/status", get(services::status))
        .route("/api/v1/service-requests", post(services::want))
        .route(
            "/api/v1/service-requests/{service}",
            delete(services::unwant),
        )
        .route("/api/v1/admin", get(services::overview))
        .route(
            "/api/v1/admin/apps",
            axum::routing::put(services::save_app).delete(services::delete_app),
        )
        .route(
            "/api/v1/admin/services/{service}",
            axum::routing::put(services::save_service),
        )
        .route(
            "/api/v1/admin/services/{service}/answer",
            post(services::answer),
        )
        .route("/api/v1/requestable", get(requests::requestable))
        .route(
            "/api/v1/requests",
            get(requests::list).post(requests::create),
        )
        .route(
            "/api/v1/requests/{request}",
            get(requests::get).delete(requests::cancel),
        )
        .route(
            "/api/v1/requests/{request}/decision",
            post(requests::decide),
        )
        .route("/api/v1/confirmations", get(confirmations::list))
        .route(
            "/api/v1/confirmations/{call}",
            get(confirmations::get).post(confirmations::answer),
        )
        .route("/api/v1/people", get(people::list))
        .route("/api/v1/people/resolve", get(people::resolve))
        .route(
            "/api/v1/contacts/connection",
            axum::routing::put(people::connect),
        )
        .route("/api/v1/contacts", post(people::save))
        .route("/api/v1/contacts/photos/{id}", get(people::photo))
        .route(
            "/api/v1/notifications/subscription",
            get(ting::subscription)
                .post(ting::enroll)
                .delete(ting::unsubscribe),
        )
        .route("/api/{*unknown}", get(not_found).post(not_found))
        .route("/api/v1/reports", post(operations::report))
        .route("/api/v1/allow", get(allowances::list).post(allowances::add))
        .route("/api/v1/allow/{account}", delete(allowances::remove))
        .route(
            "/api/v1/directory",
            get(directory::list).post(directory::create),
        )
        .route(
            "/api/v1/directory/{entry}",
            get(directory::get)
                .put(directory::update)
                .delete(directory::remove),
        )
        .route(
            "/api/v1/directory/{entry}/release",
            post(directory::request_release).delete(directory::withdraw_release),
        )
        .route("/api/v1/directory/{entry}/review", post(directory::review))
        .route(
            "/api/v1/directory/{entry}/access",
            get(directory::access_list).post(directory::share),
        )
        .route(
            "/api/v1/directory/{entry}/access/{account}",
            delete(directory::unshare),
        )
        .route(
            "/api/v1/connections",
            get(connections::list).post(connections::create),
        )
        .route(
            "/api/v1/connections/{connection}",
            get(connections::get)
                .patch(connections::update)
                .delete(connections::remove),
        )
        .route(
            "/api/v1/connections/{connection}/access",
            get(connections::access_list).post(connections::invite),
        )
        .route(
            "/api/v1/connections/{connection}/access/{account}",
            delete(connections::uninvite),
        )
        .route(
            "/api/v1/connections/{connection}/policies",
            get(connections::policies).put(connections::set_policy),
        )
        .route(
            "/api/v1/connections/{connection}/account",
            get(connections::account_get)
                .post(connections::account_set)
                .delete(connections::account_remove),
        )
        .route(
            "/api/v1/connections/{connection}/account/authorize",
            post(oauth::authorize),
        )
        .route(
            "/api/v1/connections/{connection}/mcp",
            post(execution::execute),
        )
        .route("/api/v1/calls", get(execution::list))
        .route("/api/v1/calls/{call}", get(execution::get))
        .route("/api/v1/calls/{call}/assets", get(assets::list))
        .route("/api/v1/calls/{call}/assets/{index}", get(assets::download))
        .route(
            "/api/v1/calls/{call}/assets/{index}/ticket",
            post(assets::ticket),
        )
        .route("/api/v1/calls/{call}/cancel", post(execution::cancel))
        .route("/api/v1/downloads/{ticket}", get(assets::redeem))
        .route("/api/v1/hosts", get(hosts::list).post(hosts::create))
        .route(
            "/api/v1/hosts/{host}",
            get(hosts::get).delete(hosts::remove),
        )
        .route("/api/v1/hosts/{host}/poll", post(hosts::poll))
        .route(
            "/api/v1/hosts/{host}/jobs/{job}/result",
            post(hosts::complete),
        )
        .route(
            "/api/v1/hosts/{host}/jobs/{job}/progress",
            post(hosts::progress),
        )
        .route("/webhooks/accounts", post(accounts_webhook::receive))
        .route("/oauth/start", get(oauth::start))
        .route("/oauth/client-metadata.json", get(oauth::client_metadata))
        .route("/oauth/callback", get(oauth::callback))
        .fallback(not_found)
        .layer(DefaultBodyLimit::max(20 * 1024 * 1024))
        .layer(middleware::from_fn_with_state(app.clone(), secure_headers))
        .layer(middleware::from_fn(cross_origin))
        .layer(middleware::from_fn(count_requests))
        .with_state(app)
}
fn failed(error: error::Error) -> anyhow::Error {
    anyhow::anyhow!(error.1.message)
}
async fn serve(config: Config) -> anyhow::Result<()> {
    let app = App::new(config).map_err(failed)?;
    let postgres = app.config.database_url.is_some();
    if postgres {
        postgres_store::check(&app.store).map_err(failed)?;
    } else {
        // SQLite has one copy, which does everything itself.
        directory::seed(&app).map_err(failed)?;
        calls::find_pending(&app).map_err(failed)?;
        calls::end_earlier(&app).map_err(failed)?;
    }
    let bind = &app.config.bind;
    let listener = tokio::net::TcpListener::bind(bind).await?;
    if postgres {
        postgres_store::serving(&app.store).map_err(failed)?;
    }
    tracing::info!(address=%bind,accounts=%app.config.accounts_backend_url,"Silicon Connect listening");

    let upkeep = tokio::spawn(calls::upkeep(app.clone()));
    for worker in [
        tokio::spawn(operations::report_worker(app.clone())),
        tokio::spawn(accounts::account_worker(app.clone())),
        tokio::spawn(ting::worker(app.clone())),
        tokio::spawn(execution::expiry_worker(app.clone())),
    ] {
        app.tasks.spawn(worker);
    }
    let asked = app.stopping.clone();
    tokio::spawn(async move {
        stop_signal().await;
        tracing::info!("Stopping");
        asked.cancel();
    });
    let accepting = {
        let stopping = app.stopping.clone();
        async move {
            stopping.cancelled().await;
            // Whoever sends requests here needs a moment to see that /readyz says no.
            tokio::time::sleep(Duration::from_secs(1)).await;
        }
    };
    let everything = async {
        axum::serve(listener, router(app.clone()))
            .with_graceful_shutdown(accepting)
            .await?;
        app.tasks.close();
        app.tasks.wait().await;
        std::io::Result::Ok(())
    };
    let too_long = async {
        app.stopping.cancelled().await;
        let last = (app.config.stop / 5).min(Duration::from_secs(10));
        tokio::time::sleep(app.config.stop - last).await;
        // Whoever still waits for a call hears that its outcome is unknown.
        end_calls(&app);
        tokio::time::sleep(last).await;
    };
    tokio::select! {
        ended = everything => ended?,
        _ = too_long => tracing::warn!("Stopped before every request was done"),
    }
    end_calls(&app);
    upkeep.abort();
    tracing::info!("Stopped");
    Ok(())
}
fn end_calls(app: &App) {
    if let Err(error) = calls::end_own(app) {
        tracing::error!(code = %error.1.code, "Running calls could not be recorded as unknown");
    }
}
async fn stop_signal() {
    #[cfg(unix)]
    {
        let mut terminate =
            tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
                .expect("SIGTERM handler");
        tokio::select! { _ = tokio::signal::ctrl_c() => {}, _ = terminate.recv() => {} }
    }
    #[cfg(not(unix))]
    let _ = tokio::signal::ctrl_c().await;
}
fn run(command: Command) -> anyhow::Result<()> {
    if let Command::MoveData(options) = command {
        return move_data::run(options);
    }
    let (config, warnings) = Config::from_env().map_err(|message| anyhow::anyhow!(message))?;
    if let Command::Migrate = command {
        if config.database_url.is_none() {
            tracing::info!("Nothing to do: with SQLite, `serve` prepares its own file");
            return Ok(());
        }
        App::migrate(config).map_err(failed)?;
        tracing::info!("The database is ready for this version");
        return Ok(());
    }
    for warning in warnings {
        tracing::warn!("{warning}");
    }
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(config.threads)
        // For looking up addresses, and to take over from a thread that waits for the database.
        .max_blocking_threads(16)
        .enable_all()
        .build()?;
    let ended = runtime.block_on(serve(config));
    runtime.shutdown_timeout(Duration::from_secs(1));
    ended
}
fn main() -> std::process::ExitCode {
    let cli = Cli::parse();
    tracing_subscriber::fmt()
        .json()
        .flatten_event(true)
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| "silicon_connect_server=info".into()),
        )
        .with_writer(std::io::stdout)
        .init();
    // Without the message: it could repeat what the program worked on.
    std::panic::set_hook(Box::new(|panic| {
        let place = panic.location().map(ToString::to_string);
        tracing::error!(place, "Something went wrong inside the program");
    }));
    match run(cli.command.unwrap_or(Command::Serve)) {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(error) => {
            tracing::error!("{error}");
            std::process::ExitCode::FAILURE
        }
    }
}
