//! Local MCP hosts: registered machines whose daemon long-polls for jobs.
//! A host belongs to the account that registered it; the custodian of a Silicon
//! owner may list, show and delete it, but only the owner adds connections to it.
use crate::{
    accounts::{self, AccountRow},
    auth::{self, Auth, Live},
    calls,
    error::{Error, Result},
    execution::{self, CallRecord},
    state::{App, hash, now, secret},
    store::ENV,
};
use axum::{
    Json,
    extract::{Path, State},
    http::HeaderMap,
};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use silicon_connect_core::{
    Actor, Host, HostJob, HostJobResult, HostPoll, HostPollResult, HostRegistration,
};
use std::{
    collections::{BTreeMap, HashSet},
    time::Duration,
};

#[derive(Clone, Default, Serialize, Deserialize)]
pub struct HostData {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub owner_uuid: String,
    pub created_at: i64,
    #[serde(flatten)]
    pub other: Map<String, Value>,
}
#[derive(Clone, Default, Serialize, Deserialize)]
pub struct HostRecord {
    pub host: HostData,
    pub token_hash: String,
    pub last_seen: i64,
    pub registered: Vec<String>,
    pub capabilities: BTreeMap<String, Value>,
    #[serde(flatten)]
    pub other: Map<String, Value>,
}
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum HostAccess {
    Owner,
    Custodian,
}
async fn host_access(app: &App, h: &HostRecord, who: &AccountRow) -> Result<Option<HostAccess>> {
    if h.host.owner_uuid.is_empty() {
        return Ok(None);
    }
    if h.host.owner_uuid == who.uuid {
        return Ok(Some(HostAccess::Owner));
    }
    if let Some(owner) = app.store.account(&h.host.owner_uuid)?
        && accounts::looks_after(app, who, &owner).await
    {
        return Ok(Some(HostAccess::Custodian));
    }
    Ok(None)
}
/// A host the caller owns or looks after, by exact id or name.
pub async fn resolve(app: &App, who: &AccountRow, name: &str) -> Result<(HostRecord, HostAccess)> {
    if let Some(h) = app.store.get::<HostRecord>("host", name)?
        && let Some(access) = host_access(app, &h, who).await?
    {
        return Ok((h, access));
    }
    let mut candidates = Vec::new();
    for h in app.store.list::<HostRecord>("host", Some(ENV))? {
        if h.host.name == name
            && let Some(access) = host_access(app, &h, who).await?
        {
            candidates.push((h, access));
        }
    }
    if candidates
        .iter()
        .any(|(_, access)| *access == HostAccess::Owner)
    {
        candidates.retain(|(_, access)| *access == HostAccess::Owner);
    }
    if candidates.len() > 1 {
        return Err(Error::new(
            409,
            "ambiguous_name",
            format!("More than one host you look after is named `{name}`."),
            "Use the host ID shown by host ls.",
        ));
    }
    candidates.pop().ok_or_else(Error::missing)
}
/// A host the caller itself registered (required to add connections to it).
pub async fn owned(app: &App, who: &AccountRow, name: &str) -> Result<HostRecord> {
    match resolve(app, who, name).await? {
        (h, HostAccess::Owner) => Ok(h),
        _ => Err(Error::new(
            403,
            "access_denied",
            "Only the account that registered a host can add connections to it.",
            "Ask the host's owner to add the connection, or register your own host.",
        )),
    }
}
fn view(app: &App, h: HostRecord, can_manage: bool) -> Host {
    Host {
        id: h.host.id,
        name: h.host.name,
        owner: accounts::reference(app, &h.host.owner_uuid),
        online: h.last_seen > now() - 35,
        last_seen: (h.last_seen > 0).then_some(h.last_seen),
        created_at: h.host.created_at,
        can_manage,
    }
}
pub async fn list(State(app): State<App>, a: Auth) -> Result<Json<Value>> {
    let mut out = Vec::new();
    for h in app.store.list::<HostRecord>("host", Some(ENV))? {
        if host_access(&app, &h, &a.account).await?.is_some() {
            out.push(view(&app, h, true));
        }
    }
    Ok(Json(json!({"data":out})))
}
#[derive(Deserialize)]
pub struct HostInput {
    pub name: String,
}
pub async fn create(
    State(app): State<App>,
    Live(a): Live,
    Json(input): Json<HostInput>,
) -> Result<Json<Value>> {
    if input.name.is_empty()
        || input.name.len() > 80
        || !input
            .name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"_-".contains(&b))
    {
        return Err(Error::bad(
            "Host names must contain 1–80 letters, digits, hyphens or underscores.",
        ));
    }
    let token = secret("mph_");
    let owner = a.uuid().to_owned();
    let mut record = HostRecord {
        host: HostData {
            id: String::new(),
            name: input.name,
            owner_uuid: owner.clone(),
            created_at: now(),
            other: Map::new(),
        },
        token_hash: hash(&token),
        last_seen: 0,
        registered: vec![],
        capabilities: BTreeMap::new(),
        other: Map::new(),
    };
    let name = record.host.name.clone();
    let (record, _) =
        app.store
            .create_public("host", ENV, &owner, &owner, Some(&name), None, |id| {
                record.host.id = id;
                record
            })?;
    Ok(Json(
        json!({"data":HostRegistration{host:view(&app, record, true),host_token:token}}),
    ))
}
pub async fn get(State(app): State<App>, a: Auth, Path(name): Path<String>) -> Result<Json<Value>> {
    let (h, _) = resolve(&app, &a.account, &name).await?;
    Ok(Json(json!({"data":view(&app, h, true)})))
}
pub async fn remove(
    State(app): State<App>,
    Live(a): Live,
    Path(name): Path<String>,
) -> Result<Json<Value>> {
    let (h, _) = resolve(&app, &a.account, &name).await?;
    app.store.delete("host", &h.host.id)?;
    for c in app
        .store
        .list::<crate::connections::ConnectionRecord>("connection", None)?
    {
        if c.host_id.as_deref() == Some(&h.host.id) {
            execution::invalidate_connection(&app, &c.id)?;
        }
    }
    Ok(Json(json!({"data":{"deleted":true}})))
}
/// Host daemons authenticate with their host token (`mph_…`), never a user token.
fn authenticate(app: &App, headers: &HeaderMap, id: &str) -> Result<HostRecord> {
    use subtle::ConstantTimeEq;
    let h = app
        .store
        .get::<HostRecord>("host", id)?
        .ok_or_else(host_rejected)?;
    let token = auth::bearer(headers).ok_or_else(host_rejected)?;
    if !bool::from(hash(&token).as_bytes().ct_eq(h.token_hash.as_bytes())) {
        return Err(host_rejected());
    }
    Ok(h)
}
fn host_rejected() -> Error {
    Error::new(
        401,
        "host_authentication_required",
        "This host token is missing, wrong or belongs to a deleted host.",
        "Register the host again with silicon-connect host new on that machine.",
    )
}
fn active_job_ids(host: &HostRecord) -> HashSet<String> {
    host.capabilities
        .get("active_job_ids")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .map(str::to_owned)
        .collect()
}
fn available_slots(host: &HostRecord, calls: &[CallRecord]) -> usize {
    let maximum = host
        .capabilities
        .get("max_concurrent_jobs")
        .and_then(Value::as_u64)
        .unwrap_or(4)
        .min(64) as usize;
    let reported = host
        .capabilities
        .get("active_jobs")
        .and_then(Value::as_u64)
        .unwrap_or(0)
        .min(64) as usize;
    let leased: HashSet<String> = calls
        .iter()
        .filter(|record| {
            record.host_id.as_deref() == Some(&host.host.id)
                && record.invocation.status == "running"
        })
        .map(|record| record.invocation.id.clone())
        .collect();
    let active = active_job_ids(host);
    // Terminal jobs may still be cancelling on the daemon. Count their slots
    // plus any new durable leases that its most recent heartbeat has not seen.
    let occupied = reported.max(active.len()) + leased.difference(&active).count();
    maximum.saturating_sub(occupied)
}
/// A terminal transition wins even if it raced an earlier authorization read.
fn try_lease(app: &App, candidate: &CallRecord) -> Result<Option<CallRecord>> {
    let mut leased = false;
    let result = calls::update(app, &candidate.invocation.id, |current| {
        if current.invocation.status != "queued"
            || current.expires_at <= now()
            || current.host_id != candidate.host_id
            || current.caller_uuid != candidate.caller_uuid
            || current.fingerprint != candidate.fingerprint
        {
            return false;
        }
        current.invocation.status = "running".into();
        leased = true;
        true
    })?;
    Ok(result.filter(|_| leased))
}
/// The job identity sent to the daemon.
fn job_actor(caller: &AccountRow) -> Actor {
    Actor {
        uuid: caller.uuid.clone(),
        id: caller.id.clone(),
        kind: caller.kind.clone(),
        display_name: caller.display_name.clone(),
    }
}
pub async fn poll(
    State(app): State<App>,
    headers: HeaderMap,
    Path(id): Path<String>,
    Json(input): Json<HostPoll>,
) -> Result<Json<Value>> {
    if input.registered_connections.len() > 2000 || input.capabilities.len() > 2100 {
        return Err(Error::bad("Host registration exceeds the supported limit."));
    }
    if input
        .capabilities
        .get("active_job_ids")
        .is_some_and(|value| {
            value.as_array().is_none_or(|ids| {
                ids.len() > 64
                    || ids
                        .iter()
                        .any(|id| id.as_str().is_none_or(|id| id.is_empty() || id.len() > 128))
            })
        })
    {
        return Err(Error::bad("Host active job IDs are invalid."));
    }
    let host = authenticate(&app, &headers, &id)?;
    // A connector can only register its owner's explicitly configured connections.
    let mut registered = Vec::new();
    for cid in input.registered_connections {
        if let Some(c) = app
            .store
            .get::<crate::connections::ConnectionRecord>("connection", &cid)?
            && c.host_id.as_deref() == Some(&id)
            && !c.owner_uuid.is_empty()
            && (c.owner_uuid == host.host.owner_uuid
                || crate::organizations::is_group(&c.owner_uuid))
        {
            registered.push(cid)
        }
    }
    // Only an existing host is changed: one deleted meanwhile stays deleted.
    app.store
        .update::<HostRecord>("host", &id, |h| {
            h.registered = registered;
            h.capabilities = input.capabilities;
            h.last_seen = now();
            true
        })?
        .ok_or_else(host_rejected)?;
    if app.stopping.is_cancelled() {
        // The next request may still land here. It must not turn into a busy loop.
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
    let deadline = tokio::time::Instant::now() + Duration::from_secs(20);
    let mut messages = app.copies.listen();
    let topic = calls::host_topic(&id);
    loop {
        let current_host = authenticate(&app, &headers, &id)?;
        let active_ids = active_job_ids(&current_host);
        let mut jobs = Vec::new();
        // Name only jobs the daemon still reports running; old cancellation history must
        // not make every long poll return.
        let mut cancelled = Vec::new();
        for job in &active_ids {
            if !calls::is_pending(&app, job)?
                && let Some(r) = app.store.get::<CallRecord>("call", job)?
                && r.host_id.as_deref() == Some(&id)
                && !r.pending()
            {
                cancelled.push(job.clone());
            }
        }
        for r in calls::pending(&app, Some(&id))? {
            if app.stopping.is_cancelled() {
                break;
            }
            if r.invocation.status == "running" && r.expires_at <= now() {
                let mut error = Error::new(
                    408,
                    "expired",
                    "This local request exceeded its execution deadline.",
                    "Inspect the provider before repeating an action.",
                );
                error.1.outcome_unknown = true;
                execution::finish(
                    &app,
                    &r.invocation.id,
                    HostJobResult {
                        result: None,
                        error: Some(error.1),
                    },
                )?;
                if active_ids.contains(&r.invocation.id) {
                    cancelled.push(r.invocation.id.clone());
                }
                continue;
            }
            if r.invocation.status != "queued" {
                continue;
            }
            if r.expires_at <= now() {
                execution::finish(
                    &app,
                    &r.invocation.id,
                    HostJobResult {
                        result: None,
                        error: Some(
                            Error::new(
                                408,
                                "expired",
                                "This local request expired before dispatch.",
                                "Start a new request when its host is available.",
                            )
                            .1,
                        ),
                    },
                )?;
                continue;
            }
            if !current_host
                .registered
                .contains(&r.invocation.connection_id)
            {
                continue;
            }
            if available_slots(&current_host, &calls::pending(&app, Some(&id))?) == 0 {
                continue;
            }
            let (a, c) = match execution::revalidate(&app, &r).await {
                Ok(v) => v,
                Err(e) => {
                    execution::finish(
                        &app,
                        &r.invocation.id,
                        HostJobResult {
                            result: None,
                            error: Some(e.1),
                        },
                    )?;
                    continue;
                }
            };
            // Concurrent pollers share the capacity check and lease boundary.
            let _lease_guard = app.lock(&format!("host-lease:{id}")).await?;
            // No await between the final local state checks and the durable lease.
            let fresh_host = authenticate(&app, &headers, &id)?;
            let Some(fresh_connection) = app
                .store
                .get::<crate::connections::ConnectionRecord>("connection", &c.id)?
            else {
                continue;
            };
            if !fresh_host.registered.contains(&c.id)
                || fresh_connection.version != r.connection_version
            {
                continue;
            }
            if available_slots(&fresh_host, &calls::pending(&app, Some(&id))?) == 0 {
                continue;
            }
            // Removing a grant cancels the pending call, so the lease below refuses it.
            if let Some(t) = &r.invocation.tool_name
                && !crate::connections::tool_enabled(&app, &fresh_connection, a.uuid(), t)?
            {
                continue;
            }
            let actor = job_actor(&a.account);
            let Some(current) = try_lease(&app, &r)? else {
                continue;
            };
            jobs.push(HostJob {
                id: current.invocation.id,
                connection_id: c.id,
                method: current.invocation.method,
                params: current.params,
                timeout_ms: current.timeout_ms,
                expires_at: current.expires_at,
                actor,
            });
            if jobs.len() >= 16 {
                break;
            }
        }
        cancelled.truncate(2000);
        let left = deadline.saturating_duration_since(tokio::time::Instant::now());
        if !jobs.is_empty()
            || !cancelled.is_empty()
            || left.is_zero()
            || app.stopping.is_cancelled()
        {
            return Ok(Json(json!({"data":HostPollResult{jobs,cancelled}})));
        }
        tokio::select! {
            _ = app.copies.wait(&mut messages, &topic, left) => {}
            // Empty, so that the daemon asks another copy.
            _ = app.stopping.cancelled() => {}
        }
    }
}
pub async fn complete(
    State(app): State<App>,
    headers: HeaderMap,
    Path((host_id, job_id)): Path<(String, String)>,
    Json(mut result): Json<HostJobResult>,
) -> Result<Json<Value>> {
    authenticate(&app, &headers, &host_id)?;
    let r = app
        .store
        .get::<CallRecord>("call", &job_id)?
        .ok_or_else(Error::missing)?;
    if r.host_id.as_deref() != Some(&host_id) {
        return Err(Error::denied());
    }
    if r.invocation.status == "queued" {
        return Err(Error::new(
            409,
            "job_not_leased",
            "This job has not been dispatched to the host.",
            "Only complete a job returned by poll.",
        ));
    }
    if r.pending() {
        match execution::revalidate(&app, &r).await {
            Ok((a, c)) => {
                if r.invocation.method == "tools/list"
                    && let Some(v) = &mut result.result
                {
                    execution::listed_tools(&app, &c, &a.account, &r, v).await?;
                }
            }
            Err(e) => {
                result = HostJobResult {
                    result: None,
                    error: Some(e.1),
                }
            }
        }
    }
    execution::finish(&app, &job_id, result)?;
    Ok(Json(json!({"data":{"accepted":true}})))
}
#[derive(Deserialize)]
pub struct Progress {
    pub progress: Value,
}
pub async fn progress(
    State(app): State<App>,
    headers: HeaderMap,
    Path((host_id, job_id)): Path<(String, String)>,
    Json(body): Json<Value>,
) -> Result<Json<Value>> {
    authenticate(&app, &headers, &host_id)?;
    let input: Progress = if body.is_object() {
        serde_json::from_value(body).map_err(|_| Error::bad("Progress needs a progress value."))?
    } else {
        return Err(Error::bad("Progress must be a JSON object."));
    };
    if serde_json::to_vec(&input.progress)?.len() > 65536 {
        return Err(Error::bad("Progress payload exceeds 64 KiB."));
    }
    let r = app
        .store
        .get::<CallRecord>("call", &job_id)?
        .ok_or_else(Error::missing)?;
    if r.host_id.as_deref() != Some(&host_id) {
        return Err(Error::denied());
    }
    calls::update(&app, &job_id, |current| {
        if current.invocation.status != "running" {
            return false;
        }
        current.progress = Some(input.progress);
        true
    })?;
    Ok(Json(json!({"data":{"accepted":true}})))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        execution::InvocationData,
        test_support::{Fixture, fixture},
    };
    use axum::http::StatusCode;

    fn record(owner: &str) -> HostRecord {
        HostRecord {
            host: HostData {
                id: "host".into(),
                name: "desktop".into(),
                owner_uuid: owner.into(),
                created_at: now(),
                other: Map::new(),
            },
            token_hash: hash("host-token"),
            last_seen: now(),
            registered: vec!["connection".into()],
            capabilities: BTreeMap::from([
                ("max_concurrent_jobs".into(), json!(4)),
                ("active_jobs".into(), json!(0)),
                ("active_job_ids".into(), json!([])),
            ]),
            other: Map::new(),
        }
    }
    fn stored(f: &Fixture) -> HostRecord {
        let host = record("Ada");
        f.app
            .store
            .put(
                "host",
                "host",
                ENV,
                "Ada",
                "Ada",
                Some("desktop"),
                &host,
                Some(0),
            )
            .unwrap();
        host
    }
    fn call(id: &str, status: &str) -> CallRecord {
        CallRecord {
            invocation: InvocationData {
                id: id.into(),
                connection_id: "connection".into(),
                connection_name: "fixture".into(),
                method: "tools/call".into(),
                tool_name: Some("echo".into()),
                status: status.into(),
                created_at: now(),
                ..Default::default()
            },
            caller_uuid: "Ada".into(),
            host_id: Some("host".into()),
            params: json!({"name":"echo","arguments":{}}),
            timeout_ms: 30000,
            expires_at: now() + 30,
            connection_version: 1,
            fingerprint: format!("fingerprint-{id}"),
            ..Default::default()
        }
    }
    fn headers(token: &str) -> HeaderMap {
        let mut headers = HeaderMap::new();
        headers.insert("authorization", format!("Bearer {token}").parse().unwrap());
        headers
    }

    #[tokio::test]
    async fn host_tokens_cannot_cross_hosts_and_user_tokens_are_not_host_tokens() {
        let f = fixture().await;
        f.carbon("Ada", "c:ada");
        stored(&f);
        assert!(authenticate(&f.app, &headers("host-token"), "host").is_ok());
        assert!(authenticate(&f.app, &headers("host-token"), "other-host").is_err());
        assert!(authenticate(&f.app, &headers("unrelated-token"), "host").is_err());
        let user = f.token("Ada");
        let error = authenticate(&f.app, &headers(&user), "host").err().unwrap();
        assert_eq!(error.1.code, "host_authentication_required");
    }
    #[tokio::test]
    async fn capacity_counts_cancelling_jobs_and_unacknowledged_leases() {
        let f = fixture().await;
        let mut host = stored(&f);
        assert_eq!(available_slots(&host, &[call("one", "running")]), 3);
        host.capabilities.insert("active_jobs".into(), json!(2));
        host.capabilities
            .insert("active_job_ids".into(), json!(["one", "cancelled"]));
        assert_eq!(
            available_slots(
                &host,
                &[
                    call("one", "running"),
                    call("new-lease", "running"),
                    call("cancelled", "cancelled")
                ]
            ),
            1
        );
        host.capabilities.insert("active_jobs".into(), json!(4));
        assert_eq!(available_slots(&host, &[]), 0);
        host.capabilities
            .insert("max_concurrent_jobs".into(), json!(0));
        assert_eq!(available_slots(&host, &[]), 0);
    }
    #[tokio::test]
    async fn concurrent_terminal_transitions_cannot_be_resurrected_by_leasing() {
        let f = fixture().await;
        stored(&f);
        for terminal in ["cancelled", "completed"] {
            for index in 0..20 {
                let record = call(&format!("{terminal}-{index}"), "queued");
                calls::save(&f.app, &record).unwrap();
                let barrier = std::sync::Arc::new(std::sync::Barrier::new(2));
                std::thread::scope(|scope| {
                    let other = f.app.clone();
                    let candidate = record.clone();
                    let start = barrier.clone();
                    scope.spawn(move || {
                        start.wait();
                        try_lease(&other, &candidate).unwrap();
                    });
                    barrier.wait();
                    f.app
                        .store
                        .update::<CallRecord>("call", &record.invocation.id, |current| {
                            current.invocation.status = terminal.into();
                            true
                        })
                        .unwrap();
                });
                let current = f
                    .app
                    .store
                    .get::<CallRecord>("call", &record.invocation.id)
                    .unwrap()
                    .unwrap();
                assert_eq!(current.invocation.status, terminal);
                assert!(try_lease(&f.app, &record).unwrap().is_none());
            }
        }
    }
    #[tokio::test]
    async fn cancelled_history_does_not_short_circuit_long_poll() {
        let f = fixture().await;
        stored(&f);
        calls::save(&f.app, &call("old-cancelled", "cancelled")).unwrap();
        let input = HostPoll {
            registered_connections: vec![],
            capabilities: BTreeMap::from([
                ("active_jobs".into(), json!(0)),
                ("active_job_ids".into(), json!([])),
            ]),
        };
        assert!(
            tokio::time::timeout(
                Duration::from_millis(30),
                poll(
                    State(f.app.clone()),
                    headers("host-token"),
                    Path("host".into()),
                    Json(input)
                )
            )
            .await
            .is_err()
        );
        let input = HostPoll {
            registered_connections: vec![],
            capabilities: BTreeMap::from([
                ("active_jobs".into(), json!(1)),
                ("active_job_ids".into(), json!(["old-cancelled"])),
            ]),
        };
        let Json(response) = poll(
            State(f.app.clone()),
            headers("host-token"),
            Path("host".into()),
            Json(input),
        )
        .await
        .unwrap();
        assert_eq!(response["data"]["cancelled"], json!(["old-cancelled"]));
    }

    async fn host_with_connection(
        f: &Fixture,
        owner: &str,
        auth_mode: &str,
    ) -> (String, String, String) {
        let (status, body) = f
            .as_(
                owner,
                "POST",
                "/api/v1/hosts",
                Some(json!({"name":"studio"})),
            )
            .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        let host = body["data"]["host"]["id"].as_str().unwrap().to_owned();
        let token = body["data"]["host_token"].as_str().unwrap().to_owned();
        let (status, body) = f.as_(owner, "POST", "/api/v1/connections", Some(json!({"name":"figma","transport":"http","url":"http://127.0.0.1:3845/mcp","host_id":host,"auth_mode":auth_mode,"visibility":"circle"}))).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        (host, token, body["data"]["id"].as_str().unwrap().to_owned())
    }

    #[tokio::test]
    async fn custodians_see_and_delete_a_silicons_host_but_never_add_to_it() {
        let f = fixture().await;
        f.carbon("Ada", "c:ada");
        f.silicon("Scout", "si:scout", "Ada");
        f.carbon("Cy", "c:cy");
        let (host, _, _) = host_with_connection(&f, "Scout", "none").await;
        let (_, body) = f.as_("Ada", "GET", "/api/v1/hosts", None).await;
        assert_eq!(body["data"][0]["id"], host.as_str());
        assert_eq!(body["data"][0]["owner"]["id"], "si:scout");
        assert_eq!(
            f.as_("Cy", "GET", "/api/v1/hosts", None).await.1["data"],
            json!([])
        );
        assert_eq!(
            f.as_("Cy", "GET", &format!("/api/v1/hosts/{host}"), None)
                .await
                .0,
            StatusCode::NOT_FOUND
        );
        let (status, body) = f.as_("Ada", "POST", "/api/v1/connections", Some(json!({"name":"mine","transport":"http","url":"http://127.0.0.1:3845/mcp","host_id":host,"auth_mode":"none"}))).await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
        assert_eq!(
            f.as_("Ada", "DELETE", &format!("/api/v1/hosts/{host}"), None)
                .await
                .0,
            StatusCode::OK
        );
        assert_eq!(
            f.as_("Scout", "GET", &format!("/api/v1/hosts/{host}"), None)
                .await
                .0,
            StatusCode::NOT_FOUND
        );
    }

    /// Register `connection` through a long poll, make `caller` call it, and
    /// return the job the poll hands the daemon (then complete it).
    async fn dispatch(
        f: &Fixture,
        caller: &str,
        host: &str,
        token: &str,
        connection: &str,
        capabilities: Value,
    ) -> HostJob {
        let poll_body = json!({"registered_connections":[connection],"capabilities":capabilities});
        let poll = {
            let app = f.app.clone();
            let headers = headers(token);
            let host = host.to_owned();
            let input: HostPoll = serde_json::from_value(poll_body.clone()).unwrap();
            tokio::spawn(async move { poll(State(app), headers, Path(host), Json(input)).await })
        };
        for _ in 0..200 {
            if f.app
                .store
                .get::<HostRecord>("host", host)
                .unwrap()
                .unwrap()
                .registered
                .contains(&connection.to_owned())
            {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        let pending = {
            let app = f.app.clone();
            let caller_token = f.token(caller);
            let connection = connection.to_owned();
            tokio::spawn(async move {
                use tower::ServiceExt;
                crate::router(app)
                    .oneshot(
                        axum::http::Request::post(format!("/api/v1/connections/{connection}/mcp"))
                            .header("authorization", format!("Bearer {caller_token}"))
                            .header("content-type", "application/json")
                            .body(axum::body::Body::from(
                                json!({"method":"tools/list","timeout_ms":5000}).to_string(),
                            ))
                            .unwrap(),
                    )
                    .await
                    .unwrap()
                    .status()
            })
        };
        let Json(reply) = tokio::time::timeout(Duration::from_secs(10), poll)
            .await
            .unwrap()
            .unwrap()
            .unwrap();
        let job: HostJob = serde_json::from_value(reply["data"]["jobs"][0].clone()).unwrap();
        let (status, _) = f
            .call(
                "POST",
                &format!("/api/v1/hosts/{host}/jobs/{}/result", job.id),
                Some(token),
                Some(json!({"result":{"tools":[{"name":"echo"}]},"error":null})),
            )
            .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(pending.await.unwrap(), StatusCode::OK);
        job
    }

    #[tokio::test]
    async fn jobs_name_the_caller() {
        let f = fixture().await;
        f.carbon("Ada", "c:ada");
        f.silicon("Scout", "si:scout", "Ada");
        let (host, token, connection) = host_with_connection(&f, "Ada", "none").await;
        let job = dispatch(&f, "Scout", &host, &token, &connection, json!({})).await;
        assert_eq!(job.actor.uuid, "Scout");
        assert_eq!(job.actor.id, "si:scout");
        assert_eq!(job.actor.kind, "silicon");
    }
}
