//! Made-up data only. The tests with PostgreSQL share one disposable database and
//! wait for each other.
use super::{NOT_COPIED, TABLES, move_data};
use crate::{
    accounts::AccountRow,
    calls,
    connections::{ProviderGrant, credential_key},
    copies_tests::blocking_alone,
    execution::{CallRecord, InvocationData},
    postgres_store,
    state::{App, Config, now},
    store::{ENV, KEY_CHECK, Store},
};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{collections::BTreeSet, io::Write, path::Path};

const KEY: [u8; 32] = [39; 32];
const ALICE: &str = "0a1b2c3d-alice";
const BOB: &str = "4e5f6a7b-bob";
/// Nothing of this may ever be printed.
const PRIVATE: &[&str] = &[
    ALICE,
    BOB,
    "access-secret",
    "refresh-secret",
    "header-secret",
    "Zoë 🦊",
    "docs-of-alice",
    "it's \"old\"",
    "photos.example",
    "replay-hash",
    "event-1",
    "old-record",
    "provider-state",
    "disposable-ci-only",
    "2727272727",
    "Drop me",
];
const KINDS: &[&str] = &[
    "connection",
    "credential",
    "call",
    "confirmation",
    "host",
    "report",
    "grant",
];

fn grant(connection: &str, kind: &str) -> ProviderGrant {
    let oauth = kind == "oauth";
    serde_json::from_value(json!({
        "connection_id": connection, "owner_uuid": ALICE, "label": "Zoë 🦊", "kind": kind,
        "secret": if oauth { "access-secret" } else { "header-secret" },
        "header_name": (!oauth).then_some("X-Api-Key"),
        "oauth": oauth.then(|| json!({"refresh_token":"refresh-secret","expires_at":1,"scope":""})),
    }))
    .unwrap()
}

fn call(id: String, more: Value) -> Value {
    let mut call = serde_json::to_value(CallRecord {
        invocation: InvocationData {
            id: id.clone(),
            status: "completed".into(),
            ..Default::default()
        },
        caller_uuid: ALICE.into(),
        ..Default::default()
    })
    .unwrap();
    call["id"] = json!(id);
    call["more"] = more;
    call
}
/// What a service asked before it runs the call `id`.
fn question(id: &str, answer: Option<&str>) -> Value {
    let open = answer.is_none();
    json!({
        "id": id, "caller_uuid": ALICE, "fingerprint": "f", "account": ALICE, "asked": [ALICE],
        "created_at": now(), "expires_at": now() + 86_400, "notification_id": "n",
        "title": if open { "Allow it?" } else { "" }, "message": if open { "**To:** Zoë 🦊" } else { "" },
        "choices": if open { json!([{"value":"ALLOW_ONCE","label":"Allow once","effect":"once"}]) } else { json!([]) },
        "prompt": "approval_choice", "field": "approval_choice",
        "request_state": open.then_some("provider-state"),
        "answered_by": answer.map(|_| ALICE), "answer": answer, "told": !open,
    })
}

/// A database as the real server leaves it, and rows from long ago beside them.
fn old_database(folder: &Path, key: [u8; 32]) -> Store {
    std::fs::write(folder.join("master.key"), key).unwrap();
    let store = Store::open(&folder.join("connect.sqlite"), &key).unwrap();
    let make = |kind: &str, name: Option<&str>, replay: Option<&str>, more: Value| -> String {
        let make = |id: String| match kind {
            "call" => call(id, more),
            _ => json!({"id":id,"owner_uuid":ALICE,"more":more}),
        };
        let made = store.create_public(kind, ENV, ALICE, ALICE, name, replay, make);
        made.unwrap().0["id"].as_str().unwrap().into()
    };
    let docs = make("connection", Some("docs-of-alice"), None, json!("Zoë 🦊"));
    let mail = make("connection", Some("mail"), None, Value::Null);
    let gone = make("connection", Some("Drop me"), None, json!(""));
    for (connection, kind) in [(&docs, "oauth"), (&mail, "header"), (&gone, "oauth")] {
        let (id, value) = (credential_key(connection, ALICE), grant(connection, kind));
        for _ in 0..3 {
            store
                .put("credential", &id, ENV, ALICE, ALICE, None, &value, None)
                .unwrap();
        }
    }
    store.delete_connection(&gone).unwrap();
    make("host", None, None, json!({"token_hash":"x"}));
    make(
        "call",
        None,
        Some("replay-hash"),
        json!("a".repeat(2_000_000)),
    );
    let call = make(
        "call",
        None,
        None,
        json!(["'; DROP TABLE records; --", "\u{1}\t\n", ""]),
    );
    make("call", None, None, json!(1));
    store
        .update::<Value>("call", &call, |v| {
            v["status"] = json!("completed");
            true
        })
        .unwrap();
    // A call that waits for a person's answer, one that got it, one whose content was erased,
    // and one that still ran when the server stopped.
    let left = |change: &dyn Fn(&mut CallRecord)| {
        let id = make("call", None, None, Value::Null);
        let change = |r: &mut CallRecord| {
            change(r);
            true
        };
        store.update::<CallRecord>("call", &id, change).unwrap();
        id
    };
    let waiting = left(&|r| r.invocation.status = "awaiting_confirmation".into());
    let answered = left(&|r| r.invocation.result = Some(json!({"content":[]})));
    left(&|r| r.erased = true);
    left(&|r| r.invocation.status = "running".into());
    for (id, answer) in [(&waiting, None), (&answered, Some("Allow once"))] {
        let question = question(id, answer);
        store
            .put("confirmation", id, ENV, ALICE, ALICE, None, &question, None)
            .unwrap();
    }
    let account = |uuid: &str, change: &dyn Fn(&mut AccountRow)| {
        let mut row = AccountRow::new(uuid, "carbon");
        change(&mut row);
        store.update_account(uuid, |_| Some(row)).unwrap();
    };
    account(ALICE, &|row| {
        row.display_name = "Zoë 🦊".repeat(9_000);
        row.pfp_url = Some("https://photos.example/a?b=%20c".into());
        row.version = i64::MAX;
    });
    account(BOB, &|row| {
        row.kind = "silicon".into();
        row.custodian_uuid = Some(ALICE.into());
        row.last_fid = Some(String::new());
        row.revoked_before = -1;
    });
    store.allow(BOB, ALICE, ALICE).unwrap();
    store
        .record_webhook("event-1", "profile.updated", None)
        .unwrap();
    store.record_webhook("event-2", "", Some(0)).unwrap();
    // Old environments, empty and missing names, and positions with gaps.
    for (n, (environment, name)) in [
        ("test", Some("")),
        ("sandbox-1", None),
        ("", Some("it's \"old\"")),
        ("test", Some("Zoë 🦊")),
    ]
    .into_iter()
    .enumerate()
    {
        let id = format!("old-record-{n}");
        let aad = Store::aad("connection", &id, environment, "old org", "");
        let value = store.encrypt(&json!({"id":id}), &aad).unwrap();
        let place = [-5, 0, 900, 901][n];
        store.db.lock().unwrap().execute(
            "INSERT INTO records(rowid,kind,id,environment,org_id,owner_id,name,revision,value) VALUES(?,'connection',?,?,'old org','',?,?,?)",
            rusqlite::params![place, id, environment, name, 41, value],
        ).unwrap();
    }
    store
}
fn sql(folder: &Path, sql: &str) {
    let db = rusqlite::Connection::open(folder.join("connect.sqlite")).unwrap();
    db.execute_batch(sql).unwrap();
}
/// What the API reads, in its order.
fn everything(store: &Store) -> Vec<Value> {
    let mut all = Vec::new();
    for kind in KINDS {
        for environment in [None, Some(ENV), Some("test")] {
            all.extend(store.list::<Value>(kind, environment).unwrap());
        }
    }
    all.push(json!(store.owned_by(ALICE, KINDS).unwrap()));
    all.push(json!(store.allowances(BOB).unwrap()));
    all.push(json!(store.due_accounts(i64::MAX, 100).unwrap()));
    for uuid in [ALICE, BOB] {
        all.push(json!(format!("{:?}", store.account(uuid).unwrap())));
    }
    all
}
/// Name and checksum of every file.
fn files(folder: &Path) -> Vec<(String, String)> {
    let mut files: Vec<_> = std::fs::read_dir(folder)
        .unwrap()
        .map(|file| file.unwrap())
        .map(|file| {
            let content = hex::encode(Sha256::digest(std::fs::read(file.path()).unwrap()));
            (file.file_name().into_string().unwrap(), content)
        })
        .collect();
    files.sort();
    files
}
/// Runs the command and shows that it printed nothing private and left the folder alone.
fn moved(folder: &Path, url: Option<&str>) -> Result<String, String> {
    let before = files(folder);
    let result = moved_while(folder, url, || ());
    assert_eq!(files(folder), before);
    result
}
/// The output, which does something else when the first line arrives: the old database was
/// read once by then, and nothing was copied yet.
struct Output<F>(Vec<u8>, Option<F>);
impl<F: FnOnce()> Write for Output<F> {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        if let Some(meanwhile) = self.1.take() {
            meanwhile();
        }
        self.0.write(bytes)
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}
fn moved_while(
    folder: &Path,
    url: Option<&str>,
    meanwhile: impl FnOnce(),
) -> Result<String, String> {
    let mut out = Output(Vec::new(), Some(meanwhile));
    let result = move_data(folder, None, url, &mut out);
    let mut text = String::from_utf8(out.0).unwrap();
    if let Err(error) = &result {
        text += &format!("{error:?}");
    }
    for word in PRIVATE {
        assert!(!text.contains(word), "something private was printed");
    }
    result.map(|()| text.clone()).map_err(|_| text)
}
fn stops(folder: &Path, url: Option<&str>, why: &str) {
    let text = moved(folder, url).unwrap_err();
    assert!(text.contains(why), "{text}");
}

#[test]
fn check_reads_a_stopped_a_killed_and_a_locked_folder_without_a_trace() {
    use std::os::unix::fs::PermissionsExt;
    let (folder, killed) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let store = old_database(folder.path(), KEY);
    // The files of a server that was killed: the newest rows are only in `-wal`.
    for (name, _) in files(folder.path()) {
        std::fs::copy(folder.path().join(&name), killed.path().join(&name)).unwrap();
    }
    assert_eq!(files(killed.path()).len(), 4);
    drop(store);
    assert_eq!(files(folder.path()).len(), 2);
    let text = moved(folder.path(), None).unwrap();
    assert!(text.ends_with("Nothing was written.\n"), "{text}");
    assert_eq!(text.lines().count(), 13, "{text}");
    assert!(
        text.contains("\n  credential                     2\n"),
        "{text}"
    );
    assert_eq!(moved(killed.path(), None).unwrap(), text);
    for folder in [folder.path(), killed.path()] {
        let mode = |mode| std::fs::set_permissions(folder, PermissionsExt::from_mode(mode));
        mode(0o500).unwrap();
        let read = moved(folder, None);
        mode(0o700).unwrap();
        assert_eq!(read.unwrap(), text);
    }
    std::fs::remove_file(killed.path().join("connect.sqlite-shm")).unwrap();
    stops(killed.path(), None, "Copy all three files together");
    std::fs::remove_file(killed.path().join("connect.sqlite")).unwrap();
    stops(killed.path(), None, "There is no connect.sqlite");
}

/// Each change makes a database that cannot be moved, and names what must be said about it.
const ODD: &[(&str, &str)] = &[
    (
        "UPDATE records SET name='Drop me'||char(0) WHERE rowid IN(900,901)",
        "table records, column name: text with a zero byte in 2 rows",
    ),
    (
        "UPDATE accounts SET display_name=x'5a6fc3ab'",
        "table accounts, column display_name: a value of the wrong type in 2 rows",
    ),
    (
        "UPDATE accounts SET version='event-1' WHERE kind='silicon'",
        "table accounts, column version: a value of the wrong type in 1 rows",
    ),
    (
        "UPDATE accounts SET version=1.5 WHERE kind='silicon'",
        "column version: a value of the wrong type in 1 rows",
    ),
    (
        "UPDATE accounts SET pfp_url=CAST(x'ff' AS TEXT) WHERE pfp_url IS NOT NULL",
        "table accounts, column pfp_url: text that is not UTF-8 in 1 rows",
    ),
    (
        "UPDATE records SET name=printf('%.3000c','x') WHERE rowid=900",
        "table records, column name: text too long for an index in 1 rows",
    ),
    (
        "UPDATE records SET owner_id='0a1b2c3d-alice' WHERE rowid=900",
        "Records that do not open with this key in the old database: 1 of kind connection",
    ),
    (
        "CREATE TABLE leftovers(a); INSERT INTO leftovers VALUES('Drop me')",
        "Unknown table leftovers with 1 rows",
    ),
    (
        "ALTER TABLE accounts ADD COLUMN nick TEXT; UPDATE accounts SET nick='Drop me'",
        "table accounts, unknown column nick: a value in 2 rows",
    ),
    (
        "PRAGMA foreign_keys=OFF; UPDATE public_id_replays SET id='old-record'",
        "table public_id_replays, column id: 1 rows point at a record that is not there",
    ),
    (
        "DELETE FROM public_id_allocator",
        "table public_id_allocator does not hold its one row",
    ),
    (
        "DROP TABLE silicon_allowances",
        "no table silicon_allowances",
    ),
    (
        "PRAGMA foreign_keys=ON; DELETE FROM records",
        "The old database has no records",
    ),
];
fn odd_folders() -> Vec<(tempfile::TempDir, &'static str)> {
    let good = tempfile::tempdir().unwrap();
    drop(old_database(good.path(), KEY));
    let copy = || {
        let folder = tempfile::tempdir().unwrap();
        for (name, _) in files(good.path()) {
            std::fs::copy(good.path().join(&name), folder.path().join(&name)).unwrap();
        }
        folder
    };
    let mut folders: Vec<_> = ODD
        .iter()
        .map(|(change, why)| {
            let folder = copy();
            sql(folder.path(), change);
            (folder, *why)
        })
        .collect();
    let wrong = copy();
    std::fs::write(wrong.path().join("master.key"), [40; 32]).unwrap();
    folders.push((wrong, "of kind credential"));
    let none = copy();
    std::fs::remove_file(none.path().join("master.key")).unwrap();
    folders.push((none, "There is no key"));
    let damaged = copy();
    let file = damaged.path().join("connect.sqlite");
    let mut bytes = std::fs::read(&file).unwrap();
    let middle = bytes.len() / 2;
    bytes.truncate(middle);
    std::fs::write(&file, bytes).unwrap();
    folders.push((damaged, "old database"));
    folders
}
#[test]
fn check_stops_at_everything_postgresql_would_refuse() {
    for (folder, why) in odd_folders() {
        stops(folder.path(), None, why);
    }
    // An unknown empty table or column loses nothing.
    let folder = tempfile::tempdir().unwrap();
    drop(old_database(folder.path(), KEY));
    sql(
        folder.path(),
        "CREATE TABLE leftovers(a); ALTER TABLE accounts ADD COLUMN nick TEXT",
    );
    moved(folder.path(), None).unwrap();
}

fn disposable() -> (String, postgres::Client) {
    let url = crate::copies_tests::database();
    let mut control = crate::database::postgres_client(&url).unwrap();
    control
        .batch_execute("DROP SCHEMA IF EXISTS connect CASCADE")
        .unwrap();
    (url, control)
}
/// The database as `migrate` leaves it.
fn migrated(url: &str) -> Store {
    let store = Store::postgres(url, &KEY, 2).unwrap();
    postgres_store::prepare(&store).unwrap();
    postgres_store::prepared(&store).unwrap();
    store
}
/// Every row and who wrote it, so that also a rewrite of the same row shows.
fn state(control: &mut postgres::Client) -> Vec<Option<String>> {
    let tables = TABLES.iter().map(|t| t.name).chain(NOT_COPIED);
    let rows = tables.chain(["metadata"]).map(|table| {
        format!("SELECT md5(string_agg(md5(t.xmin::text||t::text),'' ORDER BY md5(t::text))) FROM connect.{table} t")
    });
    let next = "SELECT last_value::text||is_called::text FROM connect.records_rowid_seq".into();
    rows.chain([next])
        .map(|sql| control.query_one(&sql, &[]).unwrap().get(0))
        .collect()
}

#[test]
#[ignore = "requires CONNECT_TEST_DATABASE_URL pointing to a disposable *_test database"]
fn everything_arrives_and_a_second_run_follows_the_source() {
    let _alone = blocking_alone();
    let (url, mut control) = disposable();
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join("connect.sqlite");
    let store = old_database(folder.path(), KEY);
    let content = everything(&store);
    drop(store);
    let first = moved(folder.path(), Some(&url)).unwrap();
    assert!(first.ends_with("opens with this key.\n"), "{first}");
    assert!(first.contains("now holds exactly the same"), "{first}");
    let after_first = state(&mut control);
    let again = moved(folder.path(), Some(&url)).unwrap();
    assert!(again.ends_with("Nothing was changed.\n"), "{again}");
    assert_eq!(state(&mut control), after_first);
    assert_eq!(
        first.lines().take(12).collect::<Vec<_>>(),
        again.lines().take(12).collect::<Vec<_>>()
    );
    let new = migrated(&url);
    assert_eq!(everything(&new), content);
    drop(new);

    // The old server worked on after the rehearsal.
    let store = Store::open(&path, &KEY).unwrap();
    let names = |store: &Store| -> Vec<String> {
        let all = store.list::<Value>("connection", Some(ENV)).unwrap();
        all.iter()
            .map(|c| c["id"].as_str().unwrap().into())
            .collect()
    };
    let connections = names(&store);
    store.delete_connection(&connections[1]).unwrap();
    store.disallow(BOB, ALICE).unwrap();
    store
        .put(
            "connection",
            &connections[0],
            ENV,
            ALICE,
            ALICE,
            Some("docs-of-alice"),
            &json!({"id":connections[0]}),
            None,
        )
        .unwrap();
    store
        .create_public("report", ENV, BOB, BOB, None, None, |id| json!({"id":id}))
        .unwrap();
    let content = everything(&store);
    drop(store);
    // `migrate` noted a call that was not over. The note points at a record.
    control
        .batch_execute("INSERT INTO connect.pending_calls(id,copy,alive_until) SELECT id,'',0 FROM connect.records WHERE kind='call' LIMIT 1")
        .unwrap();
    let changed = moved(folder.path(), Some(&url)).unwrap();
    assert!(changed.contains("now holds exactly the same"), "{changed}");
    let not_ready = Store::postgres(&url, &KEY, 1).unwrap();
    let refusal = postgres_store::check(&not_ready).unwrap_err().1.message;
    assert!(refusal.contains("migrate"), "{refusal}");
    drop(not_ready);
    let new = migrated(&url);
    assert_eq!(everything(&new), content);
    assert!(
        new.get::<Value>("connection", &connections[1])
            .unwrap()
            .is_none()
    );
    let open = new.list::<ProviderGrant>("credential", Some(ENV)).unwrap();
    assert_eq!(
        open.iter()
            .map(|g| (g.kind.as_str(), g.secret.as_str()))
            .collect::<Vec<_>>(),
        [("header", "header-secret")]
    );

    // While the old server runs, the copy holds what was there when it began.
    let store = Store::open(&path, &KEY).unwrap();
    let running = moved_while(folder.path(), Some(&url), || ()).unwrap();
    assert!(running.ends_with("Nothing was changed.\n"), "{running}");
    let write = || {
        store.record_webhook("event-3", "", None).unwrap();
    };
    control
        .batch_execute("DELETE FROM connect.accounts_webhook_events")
        .unwrap();
    let text = moved_while(folder.path(), Some(&url), write).unwrap();
    assert!(text.contains("now holds exactly the same"), "{text}");
    assert!(
        text.ends_with("For the last copy, stop it first.\n"),
        "{text}"
    );
    let copied = "SELECT count(*) FROM connect.accounts_webhook_events";
    let copied: i64 = control.query_one(copied, &[]).unwrap().get(0);
    assert_eq!(copied, 2);
    drop(store);
    moved(folder.path(), Some(&url)).unwrap();

    // Both sides would now give out the same new ids, and none was ever used before.
    let old = Store::open(&path, &KEY).unwrap();
    let used: BTreeSet<String> = {
        let db = old.db.lock().unwrap();
        let mut all = db.prepare("SELECT id FROM public_ids").unwrap();
        let ids = all.query_map([], |r| r.get(0)).unwrap();
        ids.collect::<rusqlite::Result<_>>().unwrap()
    };
    assert_eq!(used.len(), 12);
    for _ in 0..20 {
        let [id, same] = [&new, &old].map(|store| {
            let made = store.create_public(
                "connection",
                ENV,
                ALICE,
                ALICE,
                None,
                None,
                |id| json!({"id":id}),
            );
            made.unwrap().0["id"].as_str().unwrap().to_owned()
        });
        assert_eq!(id, same);
        assert!(!used.contains(&id));
        assert_eq!(names(&new)[0], id, "a new record comes first");
    }
    let (replayed, created) = new
        .create_public::<Value>("call", ENV, ALICE, ALICE, None, Some("replay-hash"), |_| {
            panic!("a call that already ran must not run again")
        })
        .unwrap();
    assert!(!created && replayed["more"].as_str().unwrap().len() == 2_000_000);
    drop(new);
    control
        .batch_execute("DROP SCHEMA connect CASCADE")
        .unwrap();
}

#[test]
#[ignore = "requires CONNECT_TEST_DATABASE_URL pointing to a disposable *_test database"]
fn a_question_goes_on_waiting_after_the_move() {
    let _alone = blocking_alone();
    let (url, mut control) = disposable();
    let folder = tempfile::tempdir().unwrap();
    let store = old_database(folder.path(), KEY);
    let read = |store: &Store| {
        ["call", "confirmation"].map(|kind| store.list::<Value>(kind, None).unwrap())
    };
    let [mut calls, questions] = read(&store);
    drop(store);
    moved(folder.path(), Some(&url)).unwrap();
    let mut config = Config::local(folder.path(), "http://127.0.0.1:9");
    config.database_url = Some(url);
    config.master_key = Some(KEY);
    App::migrate(config.clone()).unwrap();
    let app = App::new(config).unwrap();
    assert_eq!(read(&app.store), [calls.clone(), questions.clone()]);
    // A copy regularly ends the calls of copies that are gone. Nobody runs the one that ran
    // on the old server, and the one that waits for a person is no such call.
    calls::end_abandoned(&app).unwrap();
    let [now_calls, now_questions] = read(&app.store);
    assert_eq!(now_questions, questions);
    let status = |call: &Value| call["invocation"]["status"].as_str().unwrap().to_owned();
    let ran = calls.iter().position(|c| status(c) == "running").unwrap();
    assert_eq!(status(&now_calls[ran]), "unknown");
    calls[ran] = now_calls[ran].clone();
    assert_eq!(now_calls, calls);
    let waiting = |c: &&Value| status(c) == "awaiting_confirmation";
    assert_eq!(now_calls.iter().filter(waiting).count(), 1);
    drop(app);
    control
        .batch_execute("DROP SCHEMA connect CASCADE")
        .unwrap();
}

/// Servers before `served_at` already worked on PostgreSQL, with the same tables and key.
#[test]
#[ignore = "requires CONNECT_TEST_DATABASE_URL pointing to a disposable *_test database"]
fn data_that_somebody_else_put_there_stays() {
    let _alone = blocking_alone();
    let (url, mut control) = disposable();
    let folder = tempfile::tempdir().unwrap();
    drop(old_database(folder.path(), KEY));
    let mut untouched = || {
        let before = state(&mut control);
        stops(
            folder.path(),
            Some(&url),
            "already holds data that move-data did not put there",
        );
        assert_eq!(state(&mut control), before);
    };
    // Only `migrate` ran.
    let server = migrated(&url);
    untouched();
    // A server worked.
    server
        .create_public(
            "connection",
            ENV,
            ALICE,
            ALICE,
            None,
            None,
            |id| json!({"id":id}),
        )
        .unwrap();
    untouched();
    // Records alone are enough, whatever else is missing.
    control
        .batch_execute("DELETE FROM connect.metadata; DELETE FROM connect.public_id_allocator; DELETE FROM connect.public_ids")
        .unwrap();
    let before = state(&mut control);
    stops(folder.path(), Some(&url), "Use a new, empty database");
    assert_eq!(state(&mut control), before);
    control
        .batch_execute("DROP SCHEMA connect CASCADE")
        .unwrap();
}

#[test]
#[ignore = "requires CONNECT_TEST_DATABASE_URL pointing to a disposable *_test database"]
fn every_stop_leaves_postgresql_as_it_was() {
    let _alone = blocking_alone();
    let (url, mut control) = disposable();
    let folder = tempfile::tempdir().unwrap();
    drop(old_database(folder.path(), KEY));
    for (odd, why) in odd_folders() {
        stops(odd.path(), Some(&url), why);
    }
    let tables = "SELECT count(*) FROM pg_tables WHERE schemaname='connect'";
    let tables: i64 = control.query_one(tables, &[]).unwrap().get(0);
    assert_eq!(tables, 0);
    control
        .batch_execute(&format!(
            "CREATE SCHEMA connect; SET search_path=connect; {} {}",
            postgres_store::SCHEMA,
            postgres_store::RUNNING
        ))
        .unwrap();
    let empty = state(&mut control);
    // Something in PostgreSQL changes a row while it is copied.
    control
        .batch_execute(
            "CREATE FUNCTION connect.spoil() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN NEW.display_name:='x'; RETURN NEW; END $$;
             CREATE TRIGGER spoil BEFORE INSERT ON connect.accounts FOR EACH ROW EXECUTE FUNCTION connect.spoil();",
        )
        .unwrap();
    stops(
        folder.path(),
        Some(&url),
        "table accounts is not the same in PostgreSQL, although both have 2 rows",
    );
    control
        .batch_execute("CREATE OR REPLACE FUNCTION connect.spoil() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN RETURN NULL; END $$;")
        .unwrap();
    stops(
        folder.path(),
        Some(&url),
        "table accounts has 2 rows in the old database and 0 in PostgreSQL",
    );
    control
        .batch_execute("CREATE OR REPLACE FUNCTION connect.spoil() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN RAISE EXCEPTION '%', NEW.uuid; END $$;")
        .unwrap();
    stops(
        folder.path(),
        Some(&url),
        "PostgreSQL stopped the move (P0001)",
    );
    control
        .batch_execute("DROP TRIGGER spoil ON connect.accounts")
        .unwrap();
    // A second move-data at the same time.
    let mut other = control.transaction().unwrap();
    other
        .query("SELECT pg_advisory_xact_lock(1929374771, 1836021349)", &[])
        .unwrap();
    stops(folder.path(), Some(&url), "Another move-data runs");
    other.rollback().unwrap();
    assert_eq!(state(&mut control), empty);

    moved(folder.path(), Some(&url)).unwrap();
    drop(migrated(&url));
    let full = state(&mut control);
    // A database of another key.
    let stranger = tempfile::tempdir().unwrap();
    drop(old_database(stranger.path(), [40; 32]));
    stops(stranger.path(), Some(&url), "belongs to another master key");
    assert!(
        control
            .query_opt(
                "SELECT 1 FROM connect.metadata WHERE name=$1",
                &[&KEY_CHECK.0]
            )
            .unwrap()
            .is_some()
    );
    // A row somebody changed there afterwards is found and put right.
    control
        .batch_execute("UPDATE connect.accounts SET version=7")
        .unwrap();
    let text = moved(folder.path(), Some(&url)).unwrap();
    assert!(text.contains("now holds exactly the same"), "{text}");
    let full = {
        assert_ne!(state(&mut control), full);
        state(&mut control)
    };
    stops(
        folder.path(),
        Some("postgresql://nobody:disposable-ci-only@127.0.0.1:1/nowhere"),
        "did not accept the connection",
    );
    control
        .batch_execute("INSERT INTO connect.metadata(name,value) VALUES('served_at','1')")
        .unwrap();
    let served = state(&mut control);
    stops(
        folder.path(),
        Some(&url),
        "A server already worked on this PostgreSQL database",
    );
    assert_eq!(state(&mut control), served);
    assert_eq!(served[..7], full[..7]);
    control
        .batch_execute("DROP SCHEMA connect CASCADE")
        .unwrap();
}
