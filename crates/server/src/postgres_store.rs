//! The PostgreSQL tables, in the private `connect` schema: `migrate` makes them, `serve`
//! only checks that they are there.
use crate::{
    error::{Error, Result},
    store::{KEY_CHECK, Store},
};
use rusqlite::{OptionalExtension, params};

/// Every table of the data. Each statement may run again: an update only ever adds to it.
pub const SCHEMA: &str = "CREATE TABLE IF NOT EXISTS metadata(name TEXT PRIMARY KEY,value TEXT NOT NULL);
         CREATE TABLE IF NOT EXISTS records(rowid BIGSERIAL UNIQUE NOT NULL,kind TEXT NOT NULL,id TEXT NOT NULL,environment TEXT NOT NULL,org_id TEXT NOT NULL,owner_id TEXT NOT NULL,name TEXT,revision BIGINT NOT NULL DEFAULT 1,value TEXT NOT NULL,PRIMARY KEY(kind,id),UNIQUE(kind,environment,org_id,name));
         CREATE INDEX IF NOT EXISTS tenant_records ON records(kind,environment,org_id,owner_id);
         CREATE INDEX IF NOT EXISTS owner_records ON records(owner_id,kind);
         CREATE INDEX IF NOT EXISTS named_records ON records(kind,name);
         CREATE TABLE IF NOT EXISTS public_id_allocator(singleton BIGINT PRIMARY KEY CHECK(singleton=1),cursor TEXT NOT NULL,seed BYTEA NOT NULL CHECK(octet_length(seed)=32));
         CREATE TABLE IF NOT EXISTS public_ids(id TEXT PRIMARY KEY NOT NULL);
         CREATE TABLE IF NOT EXISTS public_id_replays(kind TEXT NOT NULL,replay_key TEXT NOT NULL,id TEXT NOT NULL,PRIMARY KEY(kind,replay_key),FOREIGN KEY(kind,id) REFERENCES records(kind,id) ON DELETE CASCADE);
         CREATE TABLE IF NOT EXISTS accounts(uuid TEXT PRIMARY KEY,kind TEXT NOT NULL DEFAULT '',id TEXT NOT NULL DEFAULT '',display_name TEXT NOT NULL DEFAULT '',pfp_url TEXT,status TEXT NOT NULL DEFAULT 'active',custodian_uuid TEXT,custodian_id TEXT,version BIGINT NOT NULL DEFAULT 0,revoked_before BIGINT NOT NULL DEFAULT 0,synced_at_ms BIGINT NOT NULL DEFAULT 0,looked_up_at BIGINT NOT NULL DEFAULT 0,last_fid TEXT,updated_at BIGINT NOT NULL DEFAULT 0,signed_in_at BIGINT NOT NULL DEFAULT 0);
         CREATE INDEX IF NOT EXISTS accounts_by_custodian ON accounts(custodian_uuid);
         CREATE TABLE IF NOT EXISTS accounts_webhook_events(event_id TEXT PRIMARY KEY,event_type TEXT NOT NULL,occurred_at_ms BIGINT,received_at BIGINT NOT NULL);
         CREATE TABLE IF NOT EXISTS silicon_allowances(silicon_uuid TEXT NOT NULL,account_uuid TEXT NOT NULL,created_by TEXT NOT NULL,created_at BIGINT NOT NULL,PRIMARY KEY(silicon_uuid,account_uuid));
         REVOKE ALL ON ALL TABLES IN SCHEMA connect FROM PUBLIC;
         REVOKE ALL ON ALL SEQUENCES IN SCHEMA connect FROM PUBLIC;";
/// What the running copies share. Nothing in here is worth keeping when none of them runs.
/// SQLite uses the same tables.
pub const RUNNING: &str = "CREATE TABLE IF NOT EXISTS pending_calls(id TEXT PRIMARY KEY,kind TEXT NOT NULL DEFAULT 'call',host_id TEXT,copy TEXT NOT NULL,alive_until BIGINT,FOREIGN KEY(kind,id) REFERENCES records(kind,id) ON DELETE CASCADE);
         CREATE INDEX IF NOT EXISTS pending_calls_by_copy ON pending_calls(copy);
         CREATE TABLE IF NOT EXISTS short_lived(name TEXT PRIMARY KEY,value TEXT NOT NULL,expires_at BIGINT NOT NULL);
         CREATE INDEX IF NOT EXISTS short_lived_by_end ON short_lived(expires_at);
         CREATE TABLE IF NOT EXISTS limits(name TEXT NOT NULL,minute BIGINT NOT NULL,used BIGINT NOT NULL,PRIMARY KEY(name,minute));";
/// Raise it with every change of the tables. `serve` starts with this one or a later one,
/// so that the version before an update can still start next to it.
const REVISION: i64 = 2;
/// The name in `metadata` of when a server first worked on this database. From then on
/// it holds newer data than the SQLite file, so `move-data` leaves it alone.
pub const SERVED: &str = "served_at";

fn refuse(problem: &str) -> Error {
    Error::new(
        500,
        "database_not_ready",
        problem,
        "Correct it and start again.",
    )
}
fn meta(store: &Store, name: &str) -> Result<Option<String>> {
    Ok(store
        .db
        .lock()?
        .query_row("SELECT value FROM metadata WHERE name=?", [name], |r| {
            r.get(0)
        })
        .optional()?)
}
/// Make the tables, and make sure that the master key opens every record. It may run any
/// number of times, also while copies of this version or the one before it run.
pub fn prepare(store: &Store) -> Result<()> {
    {
        let mut db = store.db.lock()?;
        let tx = db.transaction()?;
        tx.execute_batch(
            "CREATE SCHEMA IF NOT EXISTS connect; REVOKE ALL ON SCHEMA connect FROM PUBLIC;",
        )?;
        tx.execute_batch(SCHEMA)?;
        tx.execute_batch(RUNNING)?;
        tx.execute_batch("REVOKE ALL ON ALL TABLES IN SCHEMA connect FROM PUBLIC")?;
        tx.execute(
            "INSERT OR IGNORE INTO metadata(name,value) VALUES('schema_version','1')",
            [],
        )?;
        let version: String = tx.query_row(
            "SELECT value FROM metadata WHERE name='schema_version'",
            [],
            |r| r.get(0),
        )?;
        if version != "1" {
            return Err(refuse("This database was made by a later Silicon Connect."));
        }
        tx.execute(
            "INSERT OR IGNORE INTO public_id_allocator(singleton,cursor,seed) VALUES(1,?,?)",
            params![
                crate::public_ids::INITIAL_CURSOR,
                rand::random::<[u8; 32]>().as_slice()
            ],
        )?;
        tx.commit()?;
    }
    if !key_fits(store)? {
        // A wrong key must never start to add records of its own next to older ones.
        store
            .each::<serde::de::IgnoredAny>(None, |_| Ok(true))
            .map_err(|_| wrong_key())?;
        store.db.lock()?.execute(
            "INSERT OR IGNORE INTO metadata(name,value) VALUES(?,?)",
            params![KEY_CHECK.0, store.encrypt(&true, KEY_CHECK.1)?],
        )?;
    }
    Ok(())
}
/// After `prepare` and everything else `migrate` does: `serve` may start.
pub fn prepared(store: &Store) -> Result<()> {
    store.db.lock()?.execute(
        "INSERT INTO metadata(name,value) VALUES('revision',?1) ON CONFLICT(name) DO UPDATE SET value=excluded.value WHERE CAST(metadata.value AS BIGINT)<CAST(excluded.value AS BIGINT)",
        [REVISION.to_string()],
    )?;
    Ok(())
}
fn wrong_key() -> Error {
    refuse("CONNECT_MASTER_KEY is not the key this database was written with.")
}
/// Whether the key was checked before. An error when it is another one.
fn key_fits(store: &Store) -> Result<bool> {
    match meta(store, KEY_CHECK.0)? {
        Some(value) => match store.decrypt(&value, KEY_CHECK.1) {
            Ok(true) => Ok(true),
            _ => Err(wrong_key()),
        },
        None => Ok(false),
    }
}
/// Whether `serve` can work with this database. It changes nothing.
pub fn check(store: &Store) -> Result<()> {
    store
        .health()
        .map_err(|_| refuse("The PostgreSQL database in DATABASE_URL does not answer."))?;
    let tables: Option<String> = store.db.lock()?.query_row(
        "SELECT CAST(to_regclass('connect.metadata') AS TEXT)",
        [],
        |r| r.get(0),
    )?;
    let revision = match tables {
        Some(_) => meta(store, "revision")?.and_then(|r| r.parse::<i64>().ok()),
        None => None,
    };
    if revision.is_none_or(|revision| revision < REVISION) || !key_fits(store)? {
        return Err(refuse(
            "The database is not prepared for this version: run `silicon-connect-server migrate` first.",
        ));
    }
    Ok(())
}
/// Whether a server has worked on this database.
pub fn served(store: &Store) -> Result<bool> {
    Ok(meta(store, SERVED)?.is_some())
}
/// Remember that one does, from now on.
pub fn serving(store: &Store) -> Result<()> {
    if !served(store)? {
        store.db.lock()?.execute(
            "INSERT OR IGNORE INTO metadata(name,value) VALUES(?,?)",
            params![SERVED, crate::state::now().to_string()],
        )?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use crate::{
        accounts::AccountRow,
        store::{ENV, Store},
    };
    use serde_json::json;

    #[test]
    #[ignore = "requires CONNECT_TEST_DATABASE_URL pointing to a disposable *_test database"]
    fn postgres_runtime_contract() {
        let _alone = crate::copies_tests::blocking_alone();
        let url = crate::copies_tests::database();
        crate::copies_tests::control("DROP SCHEMA IF EXISTS connect CASCADE");
        let key = [39; 32];
        let open = |key: &[u8; 32]| Store::postgres(&url, key, 3).unwrap();
        let refused = |key: &[u8; 32]| super::check(&open(key)).unwrap_err().1.message;
        assert!(refused(&key).contains("migrate"));
        let store = open(&key);
        for _ in 0..2 {
            super::prepare(&store).unwrap();
        }
        assert!(refused(&key).contains("migrate"), "migrate did not end");
        super::prepared(&store).unwrap();
        super::check(&store).unwrap();
        assert!(!super::served(&store).unwrap());
        let (connection, _) = store
            .create_public(
                "connection",
                ENV,
                "alice",
                "alice",
                Some("docs"),
                None,
                |id| json!({"id":id,"owner_uuid":"alice","visibility":"invited","version":1}),
            )
            .unwrap();
        let id = connection["id"].as_str().unwrap();
        let (call, _) = store
            .create_public(
                "call",
                ENV,
                "alice",
                "alice",
                None,
                Some("opaque-idempotency-key"),
                |id| json!({"id":id,"invocation":{"status":"completed"},"result":"retained bytes"}),
            )
            .unwrap();
        store.put("credential","credential-id",ENV,"alice","alice",None,&json!({"connection_id":id,"access_token":"provider-secret","refresh_token":"provider-refresh"}),None).unwrap();
        store
            .put(
                "host",
                "host-id",
                ENV,
                "alice",
                "alice",
                None,
                &json!({"token_hash":"retained-host-credential"}),
                None,
            )
            .unwrap();
        store
            .update_account("alice", |_| Some(AccountRow::new("alice", "carbon")))
            .unwrap();
        store.allow("bot", "alice", "custodian").unwrap();
        store
            .record_webhook("delivered", "profile.updated", Some(1000))
            .unwrap();
        drop(store);
        assert!(refused(&[40; 32]).contains("CONNECT_MASTER_KEY"));
        assert!(super::prepare(&open(&[40; 32])).is_err());
        // Also for records that came without a key check.
        crate::copies_tests::control("DELETE FROM connect.metadata WHERE name='key_check'");
        assert!(super::prepare(&open(&[40; 32])).is_err());
        let store = open(&key);
        super::prepare(&store).unwrap();
        super::check(&store).unwrap();
        for _ in 0..2 {
            super::serving(&store).unwrap();
        }
        assert!(super::served(&store).unwrap());
        assert_eq!(
            store
                .get::<serde_json::Value>("connection", id)
                .unwrap()
                .unwrap(),
            connection
        );
        assert_eq!(
            store
                .get::<serde_json::Value>("credential", "credential-id")
                .unwrap()
                .unwrap()["access_token"],
            "provider-secret"
        );
        let (replay, created) = store
            .create_public::<serde_json::Value>(
                "call",
                ENV,
                "alice",
                "alice",
                None,
                Some("opaque-idempotency-key"),
                |_| panic!("must not execute twice"),
            )
            .unwrap();
        assert!(!created);
        assert_eq!(replay, call);
        assert!(
            store
                .put(
                    "connection",
                    id,
                    ENV,
                    "alice",
                    "alice",
                    Some("docs"),
                    &connection,
                    Some(99)
                )
                .is_err()
        );
        store
            .update::<serde_json::Value>("connection", id, |c| {
                c["version"] = json!(2);
                true
            })
            .unwrap();
        assert_eq!(
            store
                .get::<serde_json::Value>("connection", id)
                .unwrap()
                .unwrap()["version"],
            2
        );
        assert_eq!(
            store
                .list::<serde_json::Value>("connection", Some(ENV))
                .unwrap()
                .len(),
            1
        );
        assert_eq!(
            store
                .list::<serde_json::Value>("connection", None)
                .unwrap()
                .len(),
            1
        );
        assert!(store.allows("bot", "alice").unwrap());
        assert!(
            !store
                .record_webhook("delivered", "profile.updated", None)
                .unwrap()
        );
        assert!(
            store
                .record_webhook("new-event", "profile.updated", None)
                .unwrap()
        );
        store
            .update_account("alice", |a| {
                a.map(|mut a| {
                    a.display_name = "Alice".into();
                    a
                })
            })
            .unwrap();
        assert_eq!(
            store.account("alice").unwrap().unwrap().display_name,
            "Alice"
        );
        let next = store
            .create_public(
                "connection",
                ENV,
                "alice",
                "alice",
                Some("second"),
                None,
                |id| json!({"id":id}),
            )
            .unwrap()
            .0;
        assert_ne!(next["id"], connection["id"]);
        // An ignored conflict must not abort the rest of its transaction.
        store
            .transaction(|tx| {
                assert!(!tx.insert("connection", id, "alice", "alice", &connection)?);
                assert!(tx.insert("request", "after-conflict", "alice", "alice", &json!({}))?);
                Ok(())
            })
            .unwrap();
        // A session that carried something large is replaced, and the next statement goes on.
        let one = Store::postgres(&url, &key, 1).unwrap();
        let session = || -> i64 {
            let db = one.db.lock().unwrap();
            db.query_row("SELECT pg_backend_pid()", [], |r| r.get(0))
                .unwrap()
        };
        let (before, large) = (session(), json!("x".repeat(3_000_000)));
        assert_eq!(before, session());
        one.put("call", "large", ENV, "alice", "alice", None, &large, None)
            .unwrap();
        assert_ne!(before, session());
        assert_eq!(one.get("call", "large").unwrap(), Some(large));
        drop(one);
        drop(store);
        let reopened = open(&key);
        assert_eq!(
            reopened
                .get::<serde_json::Value>("call", call["id"].as_str().unwrap())
                .unwrap()
                .unwrap(),
            call
        );
        assert!(reopened.webhook_handled("new-event").unwrap());
        drop(reopened);
        tokio::runtime::Runtime::new().unwrap().block_on(async {
            let f = crate::test_support::fixture_with(crate::copies_tests::on_postgres).await;
            crate::execution::tests::content_is_erased(f).await;
        });
        crate::copies_tests::control("DROP SCHEMA connect CASCADE");
    }
}
