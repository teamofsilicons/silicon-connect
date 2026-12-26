mod accounts;
mod accounts_webhook;
mod allowances;
mod assets;
mod auth;
mod connections;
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
async fn health(State(app): State<App>) -> error::Result<Json<Value>> {
    app.store.health()?;
    Ok(Json(
        json!({"status":"ok","version":env!("CARGO_PKG_VERSION"),"source_revision":option_env!("CONNECT_BUILD_REVISION")}),
    ))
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
        .layer(middleware::from_fn(secure_headers))
        .layer(middleware::from_fn(cross_origin))
        .with_state(app)
}
async fn serve(config: Config) -> anyhow::Result<()> {
    let bind = config.bind.clone();
    let app = App::new(config).map_err(|e| anyhow::anyhow!(e.1.message))?;
    directory::seed(&app).map_err(|e| anyhow::anyhow!(e.1.message))?;
    execution::recover(&app).map_err(|e| anyhow::anyhow!(e.1.message))?;
    let shutdown = tokio_util::sync::CancellationToken::new();
    let worker = tokio::spawn(operations::report_worker(app.clone(), shutdown.clone()));
    let account_worker = tokio::spawn(accounts::account_worker(app.clone(), shutdown.clone()));
    let ting_worker = tokio::spawn(ting::worker(app.clone(), shutdown.clone()));
    let store = app.store.clone();
    let database_shutdown = shutdown.clone();
    let database_worker = tokio::spawn(async move {
        let mut timer = tokio::time::interval(std::time::Duration::from_secs(5));
        loop {
            tokio::select! {
                _ = database_shutdown.cancelled() => return false,
                _ = timer.tick() => {
                    let store = store.clone();
                    let healthy = tokio::task::spawn_blocking(move || store.health().is_ok()).await.unwrap_or(false);
                    if !healthy {
                        // Never reconnect without reacquiring the single-writer
                        // lease. Exit so systemd starts a fresh process;
                        // recovery marks uncertain calls instead of replaying them.
                        tracing::error!("Database connection lost; stopping the backend");
                        database_shutdown.cancel();
                        return true;
                    }
                }
            }
        }
    });
    let listener = tokio::net::TcpListener::bind(&bind).await?;
    tracing::info!(address=%bind,accounts=%app.config.accounts_backend_url,"Silicon Connect listening");
    let shutdown_app = app.clone();
    let worker_shutdown = shutdown.clone();
    axum::serve(listener, router(app))
        .with_graceful_shutdown(async move {
            #[cfg(unix)]
            {
                let mut terminate =
                    tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
                        .expect("SIGTERM handler");
                tokio::select! { _ = tokio::signal::ctrl_c() => {}, _ = terminate.recv() => {}, _ = worker_shutdown.cancelled() => {} }
            }
            #[cfg(not(unix))]
            {
                tokio::select! { _ = tokio::signal::ctrl_c() => {}, _ = worker_shutdown.cancelled() => {} }
            }
            worker_shutdown.cancel();
            if let Ok(connections) = shutdown_app
                .store
                .list::<connections::ConnectionRecord>("connection", None)
            {
                for connection in connections {
                    let _ = execution::invalidate_connection(&shutdown_app, &connection.id);
                }
            }
            for cancel in shutdown_app
                .active
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .values()
            {
                cancel.cancel();
            }
            shutdown_app.jobs.notify_waiters();
        })
        .await?;
    shutdown.cancel();
    let _ = worker.await;
    let _ = account_worker.await;
    let _ = ting_worker.await;
    if database_worker.await.unwrap_or(true) {
        anyhow::bail!("Database connection lost; a fresh backend instance is required");
    }
    Ok(())
}
#[tokio::main]
async fn main() -> anyhow::Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| "silicon_connect_server=info".into()),
        )
        .with_writer(std::io::stderr)
        .init();
    let cli = Cli::parse();
    if let Some(Command::MoveData(options)) = cli.command {
        return tokio::task::spawn_blocking(move || move_data::run(options)).await?;
    }
    let (config, warnings) = Config::from_env().map_err(|message| anyhow::anyhow!(message))?;
    for warning in warnings {
        tracing::warn!("{warning}");
    }
    match cli.command.unwrap_or(Command::Serve) {
        Command::Serve => serve(config).await,
        Command::MoveData(_) => unreachable!("handled before the settings are read"),
    }
}
