//! Durable bug-mail delivery.
use crate::{
    auth::Auth,
    error::{Error, Result},
    state::{App, now},
    store::ENV,
};
use axum::{Json, extract::State};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::time::Duration;
use tokio_util::sync::CancellationToken;

const REPOSITORY: &str = "https://github.com/teamofsilicons/silicon-connect";

/// Stored bug report.
#[derive(Clone, Default, Serialize, Deserialize)]
pub struct Report {
    pub id: String,
    /// The reporter's uuid.
    pub owner_uuid: String,
    /// The reporter's id when the report was sent.
    pub reporter_id: String,
    pub message: String,
    pub pr: Option<String>,
    pub status: String,
    pub failure_reason: Option<String>,
    pub attempts: u32,
    pub next_attempt_at: i64,
    pub created_at: i64,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReportInput {
    pub message: String,
    pub pr: Option<String>,
}

fn report_payload(report: &Report, from: &str, to: &str) -> Value {
    json!({"From":from,"To":to,"Subject":format!("Silicon Connect bug report {}",report.id),
        "TextBody":format!("Report: {}\nReporter: {}\n\n{}\n\nProposed fix: {}",report.id,format_args!("{} ({})",report.reporter_id,report.owner_uuid),report.message,report.pr.as_deref().unwrap_or("none")),
        "MessageStream":"outbound","TrackOpens":false,"TrackLinks":"None",
        "Headers":[{"Name":"Message-ID","Value":format!("<{}@connect.teamofsilicons.com>",report.id)}]})
}

fn validate_report(input: &ReportInput) -> Result<()> {
    if input.message.trim().is_empty() || input.message.len() > 16_384 {
        return Err(Error::bad(
            "Report message must contain 1–16384 bytes of reproduction details.",
        ));
    }
    // A report includes only explicit user text; never append sessions, provider input or local logs.
    if [
        "Bearer ", "Proof ", "mpa_", "mpr_", "mph_", "oat_", "ort_", "oac_", "ask_", "slt_",
        "sar_", "sap_", "sapr_", "whsec_", "stk-", "sa_app_", "eyJ",
    ]
    .iter()
    .any(|prefix| input.message.contains(prefix))
    {
        return Err(Error::bad(
            "The report appears to contain a credential. Remove or replace token values with [redacted] before submitting.",
        ));
    }
    if let Some(pr) = &input.pr {
        let parsed = url::Url::parse(pr)
            .map_err(|_| Error::bad("--pr must be an HTTPS pull-request URL."))?;
        if parsed.scheme() != "https"
            || parsed.host_str() != Some("github.com")
            || !parsed.username().is_empty()
            || parsed.password().is_some()
            || parsed.query().is_some()
            || parsed.fragment().is_some()
            || !parsed.path().contains("/pull/")
        {
            return Err(Error::bad(
                "--pr must be an HTTPS GitHub pull-request URL without credentials or query parameters.",
            ));
        }
    }
    Ok(())
}

pub async fn report(
    State(app): State<App>,
    auth: Auth,
    Json(input): Json<ReportInput>,
) -> Result<Json<Value>> {
    validate_report(&input)?;
    let configured = app
        .config
        .postmark_token
        .as_ref()
        .is_some_and(|token| !token.is_empty());
    let mut report = Report {
        id: String::new(),
        owner_uuid: auth.uuid().into(),
        reporter_id: auth.account.label().into(),
        message: input.message,
        pr: input.pr,
        status: if configured {
            "delivery_pending"
        } else {
            "delivery_failed"
        }
        .into(),
        failure_reason: if !configured {
            Some("POSTMARK_SERVER_TOKEN is not configured. The report is saved and delivery can resume after server configuration.".into())
        } else {
            None
        },
        attempts: 0,
        next_attempt_at: now(),
        created_at: now(),
    };
    let (report, _) =
        app.store
            .create_public("report", ENV, auth.uuid(), auth.uuid(), None, None, |id| {
                report.id = id;
                report
            })?;
    Ok(Json(
        json!({"data":{"id":report.id,"status":report.status,"delivery_detail":report.failure_reason,"repository_url":REPOSITORY}}),
    ))
}

/// Run one worker for this backend. Pending/sending records survive process restarts.
pub async fn report_worker(app: App, shutdown: CancellationToken) {
    let http = match reqwest::Client::builder()
        .timeout(Duration::from_secs(10))
        .redirect(reqwest::redirect::Policy::none())
        .build()
    {
        Ok(http) => http,
        Err(_) => {
            tracing::error!("Could not initialize bug-report mail transport");
            return;
        }
    };
    let mut tick = tokio::time::interval(Duration::from_secs(10));
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    loop {
        tokio::select! {
            _ = shutdown.cancelled() => break,
            _ = tick.tick() => {
                if let Err(error) = deliver_pending(&app, &http, "https://api.postmarkapp.com/email").await {
                    tracing::error!(code=%error.1.code,"Bug report delivery queue could not be processed");
                }
            }
        }
    }
}

async fn deliver_pending(app: &App, http: &reqwest::Client, endpoint: &str) -> Result<()> {
    let Some(token) = app
        .config
        .postmark_token
        .as_deref()
        .filter(|token| !token.is_empty())
    else {
        return Ok(());
    };
    for candidate in app.store.list::<Report>("report", Some(ENV))? {
        if !matches!(
            candidate.status.as_str(),
            "delivery_pending" | "delivery_sending" | "delivery_failed"
        ) || candidate.attempts >= 8
            || candidate.next_attempt_at > now()
        {
            continue;
        }
        let lock = app.lock(&format!("report:{}", candidate.id));
        let _guard = lock.lock().await;
        let Some(mut report) = app.store.get::<Report>("report", &candidate.id)? else {
            continue;
        };
        if report.next_attempt_at > now()
            || !matches!(
                report.status.as_str(),
                "delivery_pending" | "delivery_sending" | "delivery_failed"
            )
            || report.attempts >= 8
        {
            continue;
        }
        report.status = "delivery_sending".into();
        report.attempts += 1;
        report.next_attempt_at = now() + 60;
        app.store.update::<Report>("report", &report.id, |stored| {
            *stored = report.clone();
            true
        })?;
        let response = http
            .post(endpoint)
            .header("X-Postmark-Server-Token", token)
            .json(&report_payload(
                &report,
                &app.config.postmark_from,
                &app.config.report_to,
            ))
            .send()
            .await;
        let outcome = match response {
            Ok(response) => {
                let status = response.status();
                if status.is_success() {
                    match response.json::<Value>().await {
                        // Acceptance is terminal for our outbox, but does not confirm inbox delivery.
                        Ok(value) if value.get("ErrorCode").and_then(Value::as_i64) == Some(0) => ("delivery_accepted", None),
                        _ => ("delivery_failed", Some("Postmark did not confirm successful acceptance.".into())),
                    }
                } else { ("delivery_failed", Some(format!("Postmark returned HTTP {}.",status.as_u16()))) }
            }
            Err(_) => ("delivery_pending", Some("Postmark transport unavailable; delivery will be retried from the durable outbox.".into())),
        };
        report.status = outcome.0.into();
        report.failure_reason = outcome.1;
        report.next_attempt_at = now() + 300;
        if report.attempts >= 8 && report.status != "delivery_accepted" {
            report.status = "delivery_failed".into();
        }
        app.store.update::<Report>("report", &report.id, |stored| {
            *stored = report.clone();
            true
        })?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn reports_use_exact_recipients_and_do_not_attach_context_or_html() {
        let report = Report {
            id: "id".into(),
            owner_uuid: "zQo".into(),
            reporter_id: "c:owner".into(),
            message: "<html> remains text".into(),
            pr: None,
            status: "delivery_pending".into(),
            ..Default::default()
        };
        let payload = report_payload(
            &report,
            "connect@teamofsilicons.com",
            "a@example.com,b@example.com",
        );
        assert_eq!(payload["To"], "a@example.com,b@example.com");
        let body = payload["TextBody"].as_str().unwrap();
        assert!(body.contains("Reporter: c:owner (zQo)"), "{body}");
        assert!(!body.contains("Organization"));
        for credential in [
            "sar_refresh",
            "sap_proof",
            "whsec_secret",
            "stk-0123",
            "eyJhbGciOi",
        ] {
            assert!(
                validate_report(&ReportInput {
                    message: format!("token {credential}"),
                    pr: None
                })
                .is_err()
            );
        }
        assert!(payload.get("HtmlBody").is_none());
        assert!(payload.get("Attachments").is_none());
        assert_eq!(payload["TrackOpens"], false);
        assert!(
            validate_report(&ReportInput {
                message: "mpa_secret".into(),
                pr: None
            })
            .is_err()
        );
    }

    #[tokio::test]
    async fn report_outbox_survives_restart_and_sends_each_report_once() {
        use axum::{
            Router,
            http::{HeaderMap, StatusCode},
            routing::post,
        };
        use std::sync::{
            Arc,
            atomic::{AtomicUsize, Ordering},
        };
        let sent = Arc::new(AtomicUsize::new(0));
        let count = sent.clone();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let endpoint = format!("http://{}/email", listener.local_addr().unwrap());
        let router = Router::new().route(
            "/email",
            post(move |headers: HeaderMap, Json(payload): Json<Value>| {
                let count = count.clone();
                async move {
                    assert_eq!(headers["X-Postmark-Server-Token"], "fixture-mail-token");
                    assert_eq!(payload["To"], "connect@teamofsilicons.com");
                    if count.fetch_add(1, Ordering::SeqCst) == 0 {
                        (
                            StatusCode::SERVICE_UNAVAILABLE,
                            Json(json!({"ErrorCode":100})),
                        )
                    } else {
                        (
                            StatusCode::OK,
                            Json(json!({"ErrorCode":0,"MessageID":"fixture-message"})),
                        )
                    }
                }
            }),
        );
        let server = tokio::spawn(async move {
            axum::serve(listener, router).await.unwrap();
        });
        let directory = tempfile::tempdir().unwrap();
        let mut config = crate::state::Config::local(directory.path(), "http://127.0.0.1:1");
        config.postmark_token = Some("fixture-mail-token".into());
        let app = App::new(config.clone()).unwrap();
        for (id, status) in [
            ("production-report", "delivery_pending"),
            ("delivered-report", "delivered"),
            ("already-accepted-report", "delivery_accepted"),
        ] {
            let report = Report {
                id: id.into(),
                owner_uuid: "zQo".into(),
                reporter_id: "c:owner".into(),
                message: "Private fixture bug reproduction".into(),
                pr: None,
                status: status.into(),
                created_at: now(),
                ..Default::default()
            };
            app.store
                .put(
                    "report",
                    id,
                    "production",
                    "zQo",
                    "zQo",
                    None,
                    &report,
                    Some(0),
                )
                .unwrap();
        }
        let http = reqwest::Client::new();
        deliver_pending(&app, &http, &endpoint).await.unwrap();
        let mut failed = app
            .store
            .get::<Report>("report", "production-report")
            .unwrap()
            .unwrap();
        assert_eq!(failed.status, "delivery_failed");
        assert_eq!(failed.attempts, 1);
        failed.next_attempt_at = 0;
        failed.attempts = 7;
        app.store
            .put(
                "report",
                &failed.id,
                "production",
                "zQo",
                "zQo",
                None,
                &failed,
                None,
            )
            .unwrap();
        drop(app);
        let restarted = App::new(config).unwrap();
        deliver_pending(&restarted, &http, &endpoint).await.unwrap();
        deliver_pending(&restarted, &http, &endpoint).await.unwrap();
        assert_eq!(
            restarted
                .store
                .get::<Report>("report", "production-report")
                .unwrap()
                .unwrap()
                .status,
            "delivery_accepted"
        );
        assert_eq!(sent.load(Ordering::SeqCst), 2);
        let accepted = restarted
            .store
            .get::<Report>("report", "production-report")
            .unwrap()
            .unwrap();
        assert_eq!(accepted.attempts, 8);
        let delivered = restarted
            .store
            .get::<Report>("report", "delivered-report")
            .unwrap()
            .unwrap();
        assert_eq!(delivered.status, "delivered");
        assert_eq!(delivered.attempts, 0);
        assert_eq!(
            restarted
                .store
                .get::<Report>("report", "already-accepted-report")
                .unwrap()
                .unwrap()
                .attempts,
            0
        );
        server.abort();
    }
}
