//! Changing calls. A call lives in `records`, and as long as it is not over also in
//! `pending_calls`, with the copy that took it. So copies can tell each other's running
//! calls from those of a copy that is gone, and nobody reads old calls to find the few
//! that are waiting. Both tables, and the message to the other copies, change together.
//! A call that waits for a person's answer belongs to no copy and has no `alive_until`:
//! it outlives every copy, until somebody answers and that copy takes it.
use crate::{
    database::Transaction,
    error::Result,
    execution::CallRecord,
    state::{App, now},
    store::{ENV, Store},
};
use rusqlite::{OptionalExtension, params};
use silicon_connect_core::ApiError;
use std::{cell::Cell, time::Duration};

/// Seconds after which a copy that stopped renewing its calls counts as gone.
const ALIVE: i64 = 40;

/// Who has to look again when this call was made, is over or waits for an answer.
fn call_topic(id: &str) -> String {
    format!("call:{id}")
}
pub fn host_topic(id: &str) -> String {
    format!("host:{id}")
}
fn topics(r: &CallRecord) -> impl Iterator<Item = String> {
    let settled = !r.pending() || r.awaits_answer();
    let call = settled.then(|| call_topic(&r.invocation.id));
    call.into_iter().chain(r.host_id.as_deref().map(host_topic))
}
fn track(app: &App, tx: &Transaction<'_>, r: &CallRecord) -> Result<()> {
    if r.pending() {
        let (copy, alive) = match r.awaits_answer() {
            true => ("", None),
            false => (app.copies.id.as_str(), Some(ALIVE)),
        };
        tx.execute(
            "INSERT INTO pending_calls(id,host_id,copy,alive_until) VALUES(?,?,?,unixepoch()+?) ON CONFLICT(id) DO UPDATE SET copy=excluded.copy,alive_until=excluded.alive_until",
            params![r.invocation.id, r.host_id, copy, alive],
        )?;
    } else {
        tx.execute("DELETE FROM pending_calls WHERE id=?", [&r.invocation.id])?;
    }
    for topic in topics(r) {
        tx.notify(&topic)?;
    }
    Ok(())
}
/// Save a new call, or find the earlier one with the same `replay_key`.
pub fn create(
    app: &App,
    caller: &str,
    replay_key: Option<&str>,
    make: impl FnOnce(String) -> CallRecord,
) -> Result<(CallRecord, bool)> {
    let (r, created) = app.store.create_public_and(
        "call",
        ENV,
        caller,
        caller,
        None,
        replay_key,
        make,
        |tx, r| track(app, tx, r),
    )?;
    if created {
        topics(&r).for_each(|topic| app.copies.say(&topic));
    }
    Ok((r, created))
}
/// Change a call that is not over. `change` answers whether it did. A call that begins to
/// wait for an answer leaves its copy, and one that stops waiting belongs to this copy.
pub fn update(
    app: &App,
    id: &str,
    change: impl FnOnce(&mut CallRecord) -> bool,
) -> Result<Option<CallRecord>> {
    let waited = Cell::new(false);
    let mut moved = false;
    let r = app.store.update_and(
        "call",
        id,
        |r: &mut CallRecord| {
            waited.set(r.awaits_answer());
            r.pending() && change(r)
        },
        |tx, r| {
            moved = !r.pending() || r.awaits_answer() != waited.get();
            if moved { track(app, tx, r) } else { Ok(()) }
        },
    )?;
    if let Some(r) = r.as_ref().filter(|_| moved) {
        topics(r).for_each(|topic| app.copies.say(&topic));
    }
    Ok(r)
}
/// Every call that is not over, newest first: all, or those for one host.
pub fn pending(app: &App, host: Option<&str>) -> Result<Vec<CallRecord>> {
    let rows: Vec<(String, String)> = {
        let db = app.store.db.lock()?;
        let mut query = db.prepare("SELECT r.id,r.environment,r.org_id,r.owner_id,r.value FROM pending_calls p JOIN records r ON r.kind=p.kind AND r.id=p.id WHERE CAST(? AS TEXT) IS NULL OR p.host_id=? ORDER BY r.rowid DESC")?;
        query
            .query_map(params![host, host], |r| {
                let text = |i| r.get::<_, String>(i);
                let aad = Store::aad("call", &text(0)?, &text(1)?, &text(2)?, &text(3)?);
                Ok((aad, text(4)?))
            })?
            .collect::<rusqlite::Result<_>>()?
    };
    rows.iter()
        .map(|(aad, value)| app.store.decrypt(value, aad))
        .collect()
}
/// Whether a copy or a host still has to do something for this call.
pub fn is_pending(app: &App, id: &str) -> Result<bool> {
    Ok(app
        .store
        .db
        .lock()?
        .query_row(
            "SELECT 1 FROM pending_calls WHERE id=? AND alive_until IS NOT NULL",
            [id],
            |_| Ok(()),
        )
        .optional()?
        .is_some())
}
/// Wait until a call is over or needs somebody's answer, whichever copy says so, but not
/// longer than `at_most`. Answers whether that happened. A database that is away for a moment changes nothing.
pub async fn over(app: &App, id: &str, at_most: Duration) -> Result<bool> {
    let end = tokio::time::Instant::now() + at_most;
    let mut messages = app.copies.listen();
    let topic = call_topic(id);
    loop {
        let pending = is_pending(app, id);
        if let Ok(false) = pending {
            return Ok(true);
        }
        let left = end.saturating_duration_since(tokio::time::Instant::now());
        if left.is_zero() {
            return pending.map(|pending| !pending);
        }
        app.copies.wait(&mut messages, &topic, left).await;
    }
}

fn ids(app: &App, condition: &str) -> Result<Vec<String>> {
    let db = app.store.db.lock()?;
    let mut query = db.prepare(&format!(
        "SELECT id FROM pending_calls WHERE copy{condition}"
    ))?;
    Ok(query
        .query_map([&app.copies.id], |r| r.get(0))?
        .collect::<rusqlite::Result<_>>()?)
}
/// Say that this copy still runs its calls.
pub fn keep_alive(app: &App) -> Result<()> {
    app.store.db.lock()?.execute_alone(
        "UPDATE pending_calls SET alive_until=unixepoch()+? WHERE copy=?",
        params![ALIVE, app.copies.id],
    )?;
    Ok(())
}
/// End the calls of copies that are gone. They are never repeated.
pub fn end_abandoned(app: &App) -> Result<()> {
    end(app, ids(app, "<>? AND alive_until<unixepoch()")?)
}
/// End the calls this copy took and that are still not over.
pub fn end_own(app: &App) -> Result<()> {
    end(app, ids(app, "=?")?)
}
/// With SQLite there is no other copy: every call of an earlier start is over.
pub fn end_earlier(app: &App) -> Result<()> {
    end(app, ids(app, "<>? AND alive_until IS NOT NULL")?)
}
fn end(app: &App, calls: Vec<String>) -> Result<()> {
    for id in calls {
        update(app, &id, |r| {
            if r.awaits_answer() {
                return false;
            }
            let unknown = r.invocation.status == "running";
            r.invocation.status = if unknown { "unknown" } else { "failed" }.into();
            r.invocation.completed_at = Some(now());
            r.invocation.error = Some(ApiError {
                code: "service_restarted".into(),
                message: "The service restarted before recording a final outcome. This operation was not replayed.".into(),
                recovery: Some("Inspect the provider before starting another operation.".into()),
                outcome_unknown: unknown,
            });
            true
        })?;
    }
    Ok(())
}
/// Find the calls that were not over when a version without `pending_calls` stopped. They
/// belong to no copy, so the next copy that starts ends them, except those that wait for
/// an answer.
pub fn find_pending(app: &App) -> Result<()> {
    app.store.each::<CallRecord>(Some("call"), |r| {
        if r.pending() {
            app.store.db.lock()?.execute(
                "INSERT OR IGNORE INTO pending_calls(id,host_id,copy,alive_until) VALUES(?,?,'',?)",
                params![
                    r.invocation.id,
                    r.host_id,
                    (!r.awaits_answer()).then_some(0)
                ],
            )?;
        }
        Ok(true)
    })
}
/// Every copy runs this until it ends: it keeps its own calls, ends those of copies that
/// are gone, and one copy at a time sweeps up what has expired.
pub async fn upkeep(app: App) {
    let mut tick = tokio::time::interval(Duration::from_secs(10));
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    loop {
        tick.tick().await;
        let mut result = keep_alive(&app);
        if result.is_ok() && !app.stopping.is_cancelled() {
            result = end_abandoned(&app).and_then(|()| match app.store.claim("sweep", 55)? {
                true => app.store.sweep(),
                false => Ok(()),
            });
        }
        if let Err(error) = result {
            tracing::warn!(code = %error.1.code, "Upkeep will retry");
        }
    }
}
/// Save a call as it is, for tests.
#[cfg(test)]
pub fn save(app: &App, r: &CallRecord) -> Result<()> {
    let owner = &r.caller_uuid;
    app.store
        .put("call", &r.invocation.id, ENV, owner, owner, None, r, None)?;
    let mut db = app.store.db.lock()?;
    let tx = db.transaction()?;
    track(app, &tx, r)?;
    Ok(tx.commit()?)
}
