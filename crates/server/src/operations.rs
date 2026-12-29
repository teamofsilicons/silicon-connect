//! Bug reports. Each is saved, and the admins get it as a Ting.
use crate::{
    auth::Auth,
    error::{Error, Result},
    state::{App, id, now},
    store::{ENV, RawTx},
    ting::Notice,
};
use axum::{Json, extract::State};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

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
    /// What its Tings are about: see `ting::Notice::queue`.
    #[serde(default)]
    pub notification_id: String,
    pub created_at: i64,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReportInput {
    pub message: String,
    pub pr: Option<String>,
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
    let admins: Vec<String> = app.config.admins.iter().cloned().collect();
    let (status, failure_reason) = if admins.is_empty() {
        let nobody = "CONNECT_ADMINS names nobody here, so the report is saved but reaches nobody.";
        ("delivery_failed", Some(nobody.into()))
    } else {
        ("delivery_pending", None)
    };
    let mut report = Report {
        id: String::new(),
        owner_uuid: auth.uuid().into(),
        reporter_id: auth.account.label().into(),
        message: input.message,
        pr: input.pr,
        status: status.into(),
        failure_reason,
        notification_id: id(),
        created_at: now(),
    };
    let (report, _) = app.store.create_public_and(
        "report",
        ENV,
        auth.uuid(),
        auth.uuid(),
        None,
        None,
        |id| {
            report.id = id;
            report
        },
        |tx, report| {
            let tx = RawTx::new(tx, &app.store);
            let batch = &report.notification_id;
            notice(&app, report).queue(&app, &tx, "report", &report.id, batch, &admins)
        },
    )?;
    Ok(Json(
        json!({"data":{"id":report.id,"status":report.status,"delivery_detail":report.failure_reason,"repository_url":REPOSITORY}}),
    ))
}
fn notice<'a>(app: &App, report: &'a Report) -> Notice<'a> {
    Notice {
        event: "bugReported",
        sender: &report.owner_uuid,
        data: json!({"resource_id":report.id,"name":format!("Bug report {}", report.id),"account":report.reporter_id,
            "message":report.message,"url":report.pr.as_deref().unwrap_or(&app.config.web_url)}),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::fixture_with;

    #[test]
    fn reports_never_carry_credentials() {
        for credential in [
            "sar_refresh",
            "sap_proof",
            "whsec_secret",
            "stk-0123",
            "eyJhbGciOi",
            "mpa_secret",
        ] {
            let message = format!("token {credential}");
            assert!(validate_report(&ReportInput { message, pr: None }).is_err());
        }
    }

    #[tokio::test]
    async fn the_admins_get_each_report_as_a_ting_once() {
        let f = fixture_with(|config| config.admins.extend(["Rae".into(), "Kim".into()])).await;
        f.carbon("Ada", "c:ada");
        let pr = "https://github.com/teamofsilicons/silicon-connect/pull/1";
        for body in [
            json!({"message":"<html> stays text"}),
            json!({"message":"b","pr":pr}),
        ] {
            let (status, answer) = f.as_("Ada", "POST", "/api/v1/reports", Some(body)).await;
            assert_eq!(status, 200, "{answer}");
            assert_eq!(answer["data"]["status"], "delivery_pending");
        }
        for _ in 0..2 {
            crate::ting::deliver_due(&f.app).await.unwrap();
        }
        let tings = f.stub.tings.lock().unwrap().clone();
        assert_eq!(tings.len(), 4, "two reports, two admins");
        for admin in ["Rae", "Kim"] {
            let mut theirs = tings.iter().filter(|ting| ting["for"] == admin);
            let first = theirs.find(|ting| ting["data"]["message"] == "<html> stays text");
            let first = first.unwrap();
            assert_eq!(first["type"], "silicon-connect.bugReported");
            assert_eq!(first["from"], "Ada");
            assert_eq!(first["data"]["account"], "c:ada");
        }
        assert!(tings.iter().any(|ting| ting["data"]["url"] == pr));
    }

    #[tokio::test]
    async fn a_report_that_reaches_nobody_says_so() {
        let f = fixture_with(|_| {}).await;
        f.carbon("Ada", "c:ada");
        let body = Some(json!({"message":"It is slow"}));
        let (_, answer) = f.as_("Ada", "POST", "/api/v1/reports", body).await;
        assert_eq!(answer["data"]["status"], "delivery_failed");
        let id = answer["data"]["id"].as_str().unwrap();
        let saved = f.app.store.get::<Report>("report", id).unwrap().unwrap();
        assert_eq!(saved.message, "It is slow");
    }
}
