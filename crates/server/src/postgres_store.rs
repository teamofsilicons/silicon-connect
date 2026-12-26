//! PostgreSQL schema, in the private `connect` schema.
use crate::{database::Connection, error::Result};

pub(crate) fn initialize(db: &mut Connection) -> Result<()> {
    let tx = db.transaction()?;
    tx.execute_batch(
        "CREATE TABLE IF NOT EXISTS metadata(name TEXT PRIMARY KEY,value TEXT NOT NULL);
         CREATE TABLE IF NOT EXISTS records(rowid BIGSERIAL UNIQUE NOT NULL,kind TEXT NOT NULL,id TEXT NOT NULL,environment TEXT NOT NULL,org_id TEXT NOT NULL,owner_id TEXT NOT NULL,name TEXT,revision BIGINT NOT NULL DEFAULT 1,value TEXT NOT NULL,PRIMARY KEY(kind,id),UNIQUE(kind,environment,org_id,name));
         CREATE INDEX IF NOT EXISTS tenant_records ON records(kind,environment,org_id,owner_id);
         CREATE INDEX IF NOT EXISTS owner_records ON records(owner_id,kind);
         CREATE TABLE IF NOT EXISTS public_id_allocator(singleton BIGINT PRIMARY KEY CHECK(singleton=1),cursor TEXT NOT NULL,seed BYTEA NOT NULL CHECK(octet_length(seed)=32));
         CREATE TABLE IF NOT EXISTS public_ids(id TEXT PRIMARY KEY NOT NULL);
         CREATE TABLE IF NOT EXISTS public_id_replays(kind TEXT NOT NULL,replay_key TEXT NOT NULL,id TEXT NOT NULL,PRIMARY KEY(kind,replay_key),FOREIGN KEY(kind,id) REFERENCES records(kind,id) ON DELETE CASCADE);
         CREATE TABLE IF NOT EXISTS accounts(uuid TEXT PRIMARY KEY,kind TEXT NOT NULL DEFAULT '',id TEXT NOT NULL DEFAULT '',display_name TEXT NOT NULL DEFAULT '',pfp_url TEXT,status TEXT NOT NULL DEFAULT 'active',custodian_uuid TEXT,custodian_id TEXT,version BIGINT NOT NULL DEFAULT 0,revoked_before BIGINT NOT NULL DEFAULT 0,synced_at_ms BIGINT NOT NULL DEFAULT 0,looked_up_at BIGINT NOT NULL DEFAULT 0,last_fid TEXT,updated_at BIGINT NOT NULL DEFAULT 0,signed_in_at BIGINT NOT NULL DEFAULT 0);
         CREATE INDEX IF NOT EXISTS accounts_by_custodian ON accounts(custodian_uuid);
         CREATE TABLE IF NOT EXISTS accounts_webhook_events(event_id TEXT PRIMARY KEY,event_type TEXT NOT NULL,occurred_at_ms BIGINT,received_at BIGINT NOT NULL);
         CREATE TABLE IF NOT EXISTS silicon_allowances(silicon_uuid TEXT NOT NULL,account_uuid TEXT NOT NULL,created_by TEXT NOT NULL,created_at BIGINT NOT NULL,PRIMARY KEY(silicon_uuid,account_uuid));
         REVOKE ALL ON ALL TABLES IN SCHEMA connect FROM PUBLIC;
         REVOKE ALL ON ALL SEQUENCES IN SCHEMA connect FROM PUBLIC;",
    )?;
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
        return Err(crate::error::Error::bad(
            "Unsupported PostgreSQL store schema",
        ));
    }
    tx.execute(
        "INSERT OR IGNORE INTO public_id_allocator(singleton,cursor,seed) VALUES(1,?,?)",
        rusqlite::params![
            crate::public_ids::INITIAL_CURSOR,
            rand::random::<[u8; 32]>().as_slice()
        ],
    )?;
    tx.commit()?;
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
        let url =
            std::env::var("CONNECT_TEST_DATABASE_URL").expect("set disposable PostgreSQL URL");
        let config: postgres::Config = url.parse().unwrap();
        assert!(
            config.get_dbname().is_some_and(|n| n.ends_with("_test")),
            "test refuses a database whose name does not end in _test"
        );
        let mut control = config.connect(postgres::NoTls).unwrap();
        control
            .batch_execute("DROP SCHEMA IF EXISTS connect CASCADE")
            .unwrap();
        let key = [39; 32];
        let store = Store::open_postgres(&url, &key).unwrap();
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
        assert!(
            Store::open_postgres(&url, &[40; 32]).is_err(),
            "wrong key must refuse startup"
        );
        let store = Store::open_postgres(&url, &key).unwrap();
        assert!(
            Store::open_postgres(&url, &key).is_err(),
            "second writer must not start"
        );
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
        drop(store);
        let reopened = Store::open_postgres(&url, &key).unwrap();
        assert_eq!(
            reopened
                .get::<serde_json::Value>("call", call["id"].as_str().unwrap())
                .unwrap()
                .unwrap(),
            call
        );
        assert!(reopened.webhook_handled("new-event").unwrap());
        drop(reopened);
        let mut clear = || {
            control
                .batch_execute("DROP SCHEMA connect CASCADE")
                .unwrap()
        };
        clear();
        tokio::runtime::Runtime::new().unwrap().block_on(async {
            crate::execution::tests::content_is_erased(
                crate::test_support::fixture_with(|c| c.database_url = Some(url)).await,
            )
            .await
        });
        clear();
    }
}
