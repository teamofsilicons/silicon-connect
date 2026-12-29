use crate::database::{Connection, Pool, Transaction};
use crate::{
    accounts::AccountRow,
    error::{Error, Result},
    public_ids::{Cursor, INITIAL_CURSOR},
};
use aes_gcm::{Aes256Gcm, KeyInit, Nonce, aead::AeadInPlace};
use base64::{Engine, engine::general_purpose::STANDARD};
use rusqlite::{OptionalExtension, TransactionBehavior, params};
use serde::{Serialize, de::DeserializeOwned};
use std::{collections::HashMap, path::Path, sync::Arc};

/// The only environment new records use. Rows of removed testing environments keep
/// their own value and are never read again (they are not deleted).
pub const ENV: &str = "production";
/// Where PostgreSQL keeps a value encrypted with the master key: its name in `metadata`
/// and what binds it. A wrong key shows here before anything else is read.
pub const KEY_CHECK: (&str, &str) = ("key_check", "connect.postgres.key-check.v1");
/// `environment`, `org_id`, `owner_id` and the encrypted value of a record.
type Sealed = (String, String, String, String);
/// What a check is about to read, fetched with a few statements instead of one for each
/// answer. While it is in use, `get`, `list` and `account` answer from it; what it does not
/// hold is read as always. It is a moment's picture: make a new one for every check.
#[derive(Default)]
pub struct Ahead {
    records: HashMap<(String, String), Option<Sealed>>,
    lists: HashMap<String, Vec<(String, Sealed)>>,
    accounts: HashMap<String, Option<AccountRow>>,
}
tokio::task_local!(static AHEAD: Arc<Ahead>);
impl Ahead {
    pub async fn during<F: Future>(self, check: F) -> F::Output {
        AHEAD.scope(Arc::new(self), check).await
    }
    pub fn while_in<R>(self, check: impl FnOnce() -> R) -> R {
        AHEAD.sync_scope(Arc::new(self), check)
    }
    /// Read from it without giving it away.
    pub fn look<R>(self, read: impl FnOnce() -> R) -> (Self, R) {
        let shared = Arc::new(self);
        let result = AHEAD.sync_scope(shared.clone(), read);
        (Arc::try_unwrap(shared).unwrap_or_default(), result)
    }
    pub fn knows(&mut self, row: &AccountRow) {
        let mut row = row.clone();
        row.organization = None;
        self.accounts.insert(row.uuid.clone(), Some(row));
    }
}
/// Run something that must see what is stored now, also inside a check.
pub async fn anew<F: Future>(f: F) -> F::Output {
    Ahead::default().during(f).await
}
pub fn account_ahead(uuid: &str) -> Option<Option<AccountRow>> {
    AHEAD
        .try_with(|ahead| ahead.accounts.get(uuid).cloned())
        .ok()
        .flatten()
}
/// `(?,?),(?,?)` and so on for `count` rows. Only a few lengths exist, because every
/// connection remembers each statement it prepared: the caller repeats its last row.
fn rows_of(columns: &str, count: usize) -> (String, usize) {
    let size = count.next_power_of_two().max(4);
    (vec![columns; size].join(","), size)
}
/// How many rows one statement asks for at most.
const TOGETHER: usize = 4096;

/// All record bodies, including provider grants, jobs and results, are encrypted.
/// AAD binds ciphertext to its record and owner; indexes never contain secrets.
/// `org_id` and `owner_id` both hold the owner: an account's uuid, or an organization
/// or team key. Names are unique per owner.
pub struct Store {
    pub(crate) db: Pool,
    cipher: Aes256Gcm,
}
impl Store {
    /// Whether the database answers.
    pub fn health(&self) -> Result<()> {
        let db = self.db.lock().map_err(|_| Error::internal())?;
        let _: i64 = db.query_row("SELECT 1", [], |r| r.get(0))?;
        Ok(())
    }
    pub fn open(path: &Path, key: &[u8; 32]) -> Result<Self> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let mut db = Connection::open(path)?;
        db.busy_timeout(std::time::Duration::from_secs(10))?;
        db.execute_batch("PRAGMA journal_mode=WAL; PRAGMA synchronous=FULL; PRAGMA foreign_keys=ON; PRAGMA secure_delete=ON;
          CREATE TABLE IF NOT EXISTS records(kind TEXT NOT NULL,id TEXT NOT NULL,environment TEXT NOT NULL,org_id TEXT NOT NULL,owner_id TEXT NOT NULL,name TEXT,revision INTEGER NOT NULL DEFAULT 1,value TEXT NOT NULL,PRIMARY KEY(kind,id),UNIQUE(kind,environment,org_id,name));
          CREATE INDEX IF NOT EXISTS tenant_records ON records(kind,environment,org_id,owner_id);
          CREATE INDEX IF NOT EXISTS named_records ON records(kind,name);")?;
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        tx.execute_batch(
            "CREATE INDEX IF NOT EXISTS owner_records ON records(owner_id,kind);
             CREATE TABLE IF NOT EXISTS public_id_allocator(singleton INTEGER PRIMARY KEY CHECK(singleton=1),cursor TEXT NOT NULL,seed BLOB NOT NULL);
             CREATE TABLE IF NOT EXISTS public_ids(id TEXT PRIMARY KEY NOT NULL);
             CREATE TABLE IF NOT EXISTS public_id_replays(kind TEXT NOT NULL,replay_key TEXT NOT NULL,id TEXT NOT NULL,PRIMARY KEY(kind,replay_key),FOREIGN KEY(kind,id) REFERENCES records(kind,id) ON DELETE CASCADE);
             CREATE TABLE IF NOT EXISTS accounts(
                uuid TEXT PRIMARY KEY NOT NULL,
                kind TEXT NOT NULL DEFAULT '',
                id TEXT NOT NULL DEFAULT '',
                display_name TEXT NOT NULL DEFAULT '',
                pfp_url TEXT,
                status TEXT NOT NULL DEFAULT 'active',
                custodian_uuid TEXT,
                custodian_id TEXT,
                version INTEGER NOT NULL DEFAULT 0,
                revoked_before INTEGER NOT NULL DEFAULT 0,
                synced_at_ms INTEGER NOT NULL DEFAULT 0,
                looked_up_at INTEGER NOT NULL DEFAULT 0,
                last_fid TEXT,
                updated_at INTEGER NOT NULL DEFAULT 0,
                signed_in_at INTEGER NOT NULL DEFAULT 0);
             CREATE INDEX IF NOT EXISTS accounts_by_custodian ON accounts(custodian_uuid);
             CREATE TABLE IF NOT EXISTS accounts_webhook_events(
                event_id TEXT PRIMARY KEY NOT NULL,
                event_type TEXT NOT NULL,
                occurred_at_ms INTEGER,
                received_at INTEGER NOT NULL);
             CREATE TABLE IF NOT EXISTS silicon_allowances(
                silicon_uuid TEXT NOT NULL,
                account_uuid TEXT NOT NULL,
                created_by TEXT NOT NULL,
                created_at INTEGER NOT NULL,
                PRIMARY KEY(silicon_uuid, account_uuid));",
        )?;
        tx.execute_batch(crate::postgres_store::RUNNING)?;
        tx.execute(
            "INSERT OR IGNORE INTO public_id_allocator(singleton,cursor,seed) VALUES(1,?,?)",
            params![INITIAL_CURSOR, rand::random::<[u8; 32]>().as_slice()],
        )?;
        tx.commit()?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))?;
        }
        Ok(Self {
            db: Pool::new(vec![db]),
            cipher: Aes256Gcm::new(key.into()),
        })
    }
    /// A store on PostgreSQL with at most `connections` connections. It connects when it
    /// is first used; `postgres_store` checks and prepares the database.
    pub fn postgres(url: &str, key: &[u8; 32], connections: usize) -> Result<Self> {
        Ok(Self {
            db: Pool::new(
                (0..connections.max(1))
                    .map(|_| Connection::postgres(url))
                    .collect::<rusqlite::Result<_>>()?,
            ),
            cipher: Aes256Gcm::new(key.into()),
        })
    }
    pub(crate) fn aad(kind: &str, id: &str, env: &str, org: &str, owner: &str) -> String {
        serde_json::json!([kind, id, env, org, owner]).to_string()
    }
    pub(crate) fn encrypt<T: Serialize>(&self, value: &T, aad: &str) -> Result<String> {
        let nonce: [u8; 12] = rand::random();
        // In place, here and below: a record can be large.
        let mut packed = serde_json::to_vec(value)?;
        self.cipher
            .encrypt_in_place(Nonce::from_slice(&nonce), aad.as_bytes(), &mut packed)
            .map_err(|_| Error::internal())?;
        packed.splice(..0, nonce);
        Ok(STANDARD.encode(packed))
    }
    pub(crate) fn decrypt<T: DeserializeOwned>(&self, value: &str, aad: &str) -> Result<T> {
        Self::decrypt_cipher(&self.cipher, value, aad)
    }
    /// Whether `value` was encrypted with `key` for exactly the record `aad` names.
    pub fn opens(key: &[u8; 32], value: &str, aad: &str) -> bool {
        Self::decrypt_cipher::<serde::de::IgnoredAny>(&Aes256Gcm::new(key.into()), value, aad)
            .is_ok()
    }
    fn decrypt_cipher<T: DeserializeOwned>(
        cipher: &Aes256Gcm,
        value: &str,
        aad: &str,
    ) -> Result<T> {
        let mut packed = STANDARD.decode(value).map_err(|_| Error::internal())?;
        if packed.len() < 28 {
            return Err(Error::internal());
        }
        let nonce: Vec<u8> = packed.drain(..12).collect();
        cipher
            .decrypt_in_place(Nonce::from_slice(&nonce), aad.as_bytes(), &mut packed)
            .map_err(|_| Error::internal())?;
        Ok(serde_json::from_slice(&packed)?)
    }
    /// Allocate and insert a public resource atomically. Rollback consumes no ID;
    /// committed IDs are never reused, including after deletion or environment cleanup.
    /// A replay key is private and is scoped by the caller before reaching this API.
    /// The closure must not call the store. The boolean reports a new record.
    #[allow(clippy::too_many_arguments)] // Explicit scope fields (environment, owner namespace, owner) bind encrypted values and replay lookup.
    pub fn create_public<T: Serialize + DeserializeOwned>(
        &self,
        kind: &str,
        env: &str,
        org: &str,
        owner: &str,
        name: Option<&str>,
        replay_key: Option<&str>,
        make: impl FnOnce(String) -> T,
    ) -> Result<(T, bool)> {
        self.create_public_and(kind, env, org, owner, name, replay_key, make, |_, _| Ok(()))
    }
    /// `create_public`, with more writes about a new record in the same transaction.
    #[allow(clippy::too_many_arguments)] // As above.
    pub(crate) fn create_public_and<T: Serialize + DeserializeOwned>(
        &self,
        kind: &str,
        env: &str,
        org: &str,
        owner: &str,
        name: Option<&str>,
        replay_key: Option<&str>,
        make: impl FnOnce(String) -> T,
        and: impl FnOnce(&Transaction<'_>, &T) -> Result<()>,
    ) -> Result<(T, bool)> {
        if !matches!(
            kind,
            "connection" | "host" | "call" | "report" | "directory" | "catalog"
        ) {
            return Err(Error::internal());
        }
        let mut db = self.db.lock().map_err(|_| Error::internal())?;
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        if let Some(key) = replay_key {
            // Previous versions stored keyed invocations directly under this hash.
            // Keep those records and uncertain-outcome replay behavior intact.
            let row: Option<(String, String)> = tx.query_row(
                "SELECT id,value FROM records WHERE kind=?1 AND environment=?2 AND org_id=?3 AND owner_id=?4 AND (id=(SELECT id FROM public_id_replays WHERE kind=?1 AND replay_key=?5) OR id=?5) LIMIT 1",
                params![kind, env, org, owner, key],
                |row| Ok((row.get(0)?, row.get(1)?)),
            ).optional()?;
            if let Some((id, value)) = row {
                let value = self.decrypt(&value, &Self::aad(kind, &id, env, org, owner))?;
                tx.commit()?;
                return Ok((value, false));
            }
        }
        let (cursor, seed): (String, Vec<u8>) = tx.query_row(
            "SELECT cursor,seed FROM public_id_allocator WHERE singleton=1",
            [],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )?;
        let seed: [u8; 32] = seed.try_into().map_err(|_| Error::internal())?;
        let mut cursor = Cursor::parse(&cursor)?;
        let id = loop {
            let candidate = cursor.public_id(&seed);
            cursor.next();
            // Only pre-existing legacy/imported identifiers can occupy a position
            // ahead of the cursor. Traverse the bijection, never random retries.
            if tx.execute(
                "INSERT OR IGNORE INTO public_ids(id) VALUES(?)",
                [&candidate],
            )? == 1
            {
                break candidate;
            }
        };
        let value = make(id.clone());
        let cipher = self.encrypt(&value, &Self::aad(kind, &id, env, org, owner))?;
        tx.execute(
            "INSERT INTO records(kind,id,environment,org_id,owner_id,name,value) VALUES(?,?,?,?,?,?,?)",
            params![kind, id, env, org, owner, name, cipher],
        )?;
        if let Some(key) = replay_key {
            tx.execute(
                "INSERT INTO public_id_replays(kind,replay_key,id) VALUES(?,?,?)",
                params![kind, key, id],
            )?;
        }
        tx.execute(
            "UPDATE public_id_allocator SET cursor=? WHERE singleton=1",
            [cursor.encoded()],
        )?;
        and(&tx, &value)?;
        tx.commit()?;
        Ok((value, true))
    }
    #[allow(clippy::too_many_arguments)] // Explicit scope/AAD fields keep each write auditable.
    pub fn put<T: Serialize>(
        &self,
        kind: &str,
        id: &str,
        env: &str,
        org: &str,
        owner: &str,
        name: Option<&str>,
        value: &T,
        expected: Option<i64>,
    ) -> Result<()> {
        let cipher = self.encrypt(value, &Self::aad(kind, id, env, org, owner))?;
        let mut db = self.db.lock().map_err(|_| Error::internal())?;
        let tx = db.transaction()?;
        let rev: Option<i64> = tx
            .query_row(
                "SELECT revision FROM records WHERE kind=? AND id=?",
                params![kind, id],
                |r| r.get(0),
            )
            .optional()?;
        if let Some(expected) = expected
            && rev.unwrap_or(0) != expected
        {
            return Err(Error::new(
                409,
                "revision_conflict",
                "This record changed while you were editing it.",
                "Refresh it and apply your change again.",
            ));
        }
        tx.execute("INSERT INTO records(kind,id,environment,org_id,owner_id,name,value) VALUES(?,?,?,?,?,?,?) ON CONFLICT(kind,id) DO UPDATE SET environment=excluded.environment,org_id=excluded.org_id,owner_id=excluded.owner_id,name=excluded.name,value=excluded.value,revision=records.revision+1",params![kind,id,env,org,owner,name,cipher])?;
        tx.commit()?;
        Ok(())
    }
    /// Delete the records of `kinds` whose encrypted value names `connection_id`
    /// (grants, policies, credentials and OAuth attempts). A credential's provider
    /// account epoch goes with it.
    fn delete_connection_records(
        &self,
        tx: &Transaction<'_>,
        connection_id: &str,
        kinds: &[&str],
    ) -> Result<()> {
        for kind in kinds {
            let rows = {
                let mut statement = tx.prepare(
                    "SELECT id,environment,org_id,owner_id,value FROM records WHERE kind=?",
                )?;
                statement
                    .query_map([kind], |row| {
                        Ok((
                            row.get::<_, String>(0)?,
                            row.get::<_, String>(1)?,
                            row.get::<_, String>(2)?,
                            row.get::<_, String>(3)?,
                            row.get::<_, String>(4)?,
                        ))
                    })?
                    .collect::<std::result::Result<Vec<_>, _>>()?
            };
            for (id, env, org, owner, cipher) in rows {
                let value: serde_json::Value =
                    self.decrypt(&cipher, &Self::aad(kind, &id, &env, &org, &owner))?;
                if value
                    .get("connection_id")
                    .and_then(serde_json::Value::as_str)
                    == Some(connection_id)
                {
                    tx.execute(
                        "DELETE FROM records WHERE kind=? AND id=?",
                        params![kind, id],
                    )?;
                    if *kind == "credential" {
                        tx.execute(
                            "DELETE FROM records WHERE kind='account_epoch' AND id=?",
                            [&id],
                        )?;
                    }
                }
            }
        }
        Ok(())
    }
    /// Run `f` in one transaction: every write in it commits, or none does.
    pub fn transaction<R>(&self, f: impl FnOnce(&RawTx<'_, '_>) -> Result<R>) -> Result<R> {
        let mut db = self.db.lock().map_err(|_| Error::internal())?;
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let result = f(&RawTx::new(&tx, self))?;
        tx.commit()?;
        Ok(result)
    }
    /// Add these records to `ahead`.
    pub fn fetch(&self, ahead: &mut Ahead, mut keys: Vec<(&str, String)>) -> Result<()> {
        keys.sort_unstable();
        keys.dedup();
        for keys in keys.chunks(TOGETHER) {
            let (rows, size) = rows_of("(?,?)", keys.len());
            let last = keys.last().expect("chunks are not empty");
            let values: Vec<_> = (keys.iter())
                .chain(std::iter::repeat_n(last, size - keys.len()))
                .flat_map(|(kind, id)| [kind.to_string().into(), id.clone().into()])
                .collect();
            for (kind, id) in keys {
                ahead.records.insert((kind.to_string(), id.clone()), None);
            }
            let db = self.db.lock()?;
            let found = db
                .prepare(&format!("SELECT kind,id,environment,org_id,owner_id,value FROM records WHERE (kind,id) IN (VALUES {rows})"))?
                .query_map(values, |r| {
                    let text = |i| r.get::<_, String>(i);
                    Ok(((text(0)?, text(1)?), Some((text(2)?, text(3)?, text(4)?, text(5)?))))
                })?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            ahead.records.extend(found);
        }
        Ok(())
    }
    /// Add every record of `kind` to `ahead`.
    pub fn fetch_all(&self, ahead: &mut Ahead, kind: &str) -> Result<()> {
        ahead.lists.insert(kind.into(), self.sealed(kind, None)?);
        Ok(())
    }
    /// Add these accounts to `ahead`.
    pub fn fetch_accounts(&self, ahead: &mut Ahead, mut uuids: Vec<String>) -> Result<()> {
        uuids.retain(|uuid| !ahead.accounts.contains_key(uuid));
        uuids.sort_unstable();
        uuids.dedup();
        for uuids in uuids.chunks(TOGETHER) {
            let (rows, size) = rows_of("?", uuids.len());
            let mut values = uuids.to_vec();
            values.resize(size, uuids.last().expect("chunks are not empty").clone());
            let found = self.accounts_in(&rows, values)?;
            ahead
                .accounts
                .extend(uuids.iter().map(|uuid| (uuid.clone(), None)));
            let found = found.into_iter().map(|row| (row.uuid.clone(), Some(row)));
            ahead.accounts.extend(found);
        }
        Ok(())
    }
    /// The records of `kind` in this environment with this name, and the one with this id.
    pub fn called<T: DeserializeOwned>(&self, kind: &str, selector: &str) -> Result<Vec<T>> {
        let rows = {
            let db = self.db.lock()?;
            let mut query = db.prepare("SELECT id,environment,org_id,owner_id,value FROM records WHERE kind=? AND (id=? OR (name=? AND environment=?)) ORDER BY rowid DESC")?;
            query
                .query_map(params![kind, selector, selector, ENV], sealed_row)?
                .collect::<rusqlite::Result<Vec<_>>>()?
        };
        self.open_all(kind, rows)
    }
    pub fn get<T: DeserializeOwned>(&self, kind: &str, id: &str) -> Result<Option<T>> {
        let ahead = AHEAD.try_with(|ahead| match ahead.lists.get(kind) {
            Some(all) => Some(
                all.iter()
                    .find(|(i, _)| i == id)
                    .map(|(_, row)| row.clone()),
            ),
            None => ahead.records.get(&(kind.into(), id.into())).cloned(),
        });
        if let Ok(Some(row)) = ahead {
            return row
                .map(|(env, org, owner, value)| {
                    self.decrypt(&value, &Self::aad(kind, id, &env, &org, &owner))
                })
                .transpose();
        }
        let row: Option<Sealed> = self
            .db
            .lock()
            .map_err(|_| Error::internal())?
            .query_row(
                "SELECT environment,org_id,owner_id,value FROM records WHERE kind=? AND id=?",
                params![kind, id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
            )
            .optional()?;
        row.map(|(env, org, owner, value)| {
            self.decrypt(&value, &Self::aad(kind, id, &env, &org, &owner))
        })
        .transpose()
    }
    pub fn list<T: DeserializeOwned>(&self, kind: &str, env: Option<&str>) -> Result<Vec<T>> {
        let mut rows = match AHEAD.try_with(|ahead| ahead.lists.get(kind).cloned()) {
            Ok(Some(rows)) => rows,
            _ => self.sealed(kind, env)?,
        };
        rows.retain(|(_, (environment, ..))| env.is_none_or(|env| env == environment));
        self.open_all(kind, rows)
    }
    fn sealed(&self, kind: &str, env: Option<&str>) -> Result<Vec<(String, Sealed)>> {
        let db = self.db.lock()?;
        let mut query = db.prepare("SELECT id,environment,org_id,owner_id,value FROM records WHERE kind=? AND (CAST(? AS TEXT) IS NULL OR environment=?) ORDER BY rowid DESC")?;
        Ok(query
            .query_map(params![kind, env, env], sealed_row)?
            .collect::<rusqlite::Result<_>>()?)
    }
    fn open_all<T: DeserializeOwned>(
        &self,
        kind: &str,
        rows: Vec<(String, Sealed)>,
    ) -> Result<Vec<T>> {
        rows.into_iter()
            .map(|(id, (env, org, owner, value))| {
                self.decrypt(&value, &Self::aad(kind, &id, &env, &org, &owner))
            })
            .collect()
    }
    /// The records of `kind` after row `after`, oldest first. `f` gets each with its row
    /// and answers whether to go on; it may use the store.
    pub fn oldest_first<T: DeserializeOwned>(
        &self,
        kind: &str,
        mut after: i64,
        mut f: impl FnMut(i64, T) -> Result<bool>,
    ) -> Result<()> {
        loop {
            let row: Option<(i64, String, Sealed)> = self.db.lock()?.query_row(
                "SELECT rowid,id,environment,org_id,owner_id,value FROM records WHERE kind=? AND rowid>? ORDER BY rowid LIMIT 1",
                params![kind, after],
                |r| Ok((r.get(0)?, r.get(1)?, (r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?))),
            ).optional()?;
            let Some((rowid, id, (env, org, owner, value))) = row else {
                return Ok(());
            };
            after = rowid;
            let value = self.decrypt(&value, &Self::aad(kind, &id, &env, &org, &owner))?;
            if !f(rowid, value)? {
                return Ok(());
            }
        }
    }
    /// Every record of `kind`, or of all kinds, newest first, with only about 4 MB of them
    /// in memory: one can hold a large result. `f` answers whether to go on; it may use the
    /// store.
    pub fn each<T: DeserializeOwned>(
        &self,
        kind: Option<&str>,
        mut f: impl FnMut(T) -> Result<bool>,
    ) -> Result<()> {
        const TOGETHER: i64 = 4 * 1024 * 1024;
        let mut before = i64::MAX;
        loop {
            let page: Vec<(String, String)> = {
                let db = self.db.lock()?;
                let sizes: Vec<(i64, i64)> = db
                    .prepare("SELECT rowid,length(value) FROM records WHERE (CAST(? AS TEXT) IS NULL OR kind=?) AND rowid<? ORDER BY rowid DESC LIMIT 25")?
                    .query_map(params![kind, kind, before], |r| Ok((r.get(0)?, r.get(1)?)))?
                    .collect::<rusqlite::Result<_>>()?;
                let Some((first, mut size)) = sizes.first().copied() else {
                    return Ok(());
                };
                let mut last = first;
                for (rowid, length) in &sizes[1..] {
                    size += length;
                    if size > TOGETHER {
                        break;
                    }
                    last = *rowid;
                }
                before = last;
                db.prepare("SELECT kind,id,environment,org_id,owner_id,value FROM records WHERE (CAST(? AS TEXT) IS NULL OR kind=?) AND rowid BETWEEN ? AND ? ORDER BY rowid DESC")?
                    .query_map(params![kind, kind, last, first], |r| {
                        let text = |i| r.get::<_, String>(i);
                        let aad = Self::aad(&text(0)?, &text(1)?, &text(2)?, &text(3)?, &text(4)?);
                        Ok((aad, text(5)?))
                    })?
                    .collect::<rusqlite::Result<_>>()?
            };
            for (aad, value) in page {
                if !f(self.decrypt(&value, &aad)?)? {
                    return Ok(());
                }
            }
        }
    }
    /// Atomically change an existing encrypted record. The closure cannot access
    /// this store; use it to fence job completion, cancellation and progress.
    pub fn update<T: Serialize + DeserializeOwned>(
        &self,
        kind: &str,
        id: &str,
        change: impl FnOnce(&mut T) -> bool,
    ) -> Result<Option<T>> {
        self.update_and(kind, id, change, |_, _| Ok(()))
    }
    /// `update`, with more writes about a changed record in the same transaction.
    pub(crate) fn update_and<T: Serialize + DeserializeOwned>(
        &self,
        kind: &str,
        id: &str,
        change: impl FnOnce(&mut T) -> bool,
        and: impl FnOnce(&Transaction<'_>, &T) -> Result<()>,
    ) -> Result<Option<T>> {
        let mut db = self.db.lock().map_err(|_| Error::internal())?;
        let tx = db.transaction()?;
        let row: Option<(String, String, String, String)> = tx
            .query_row(
                "SELECT environment,org_id,owner_id,value FROM records WHERE kind=? AND id=?",
                params![kind, id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
            )
            .optional()?;
        let Some((env, org, owner, cipher)) = row else {
            return Ok(None);
        };
        let aad = Self::aad(kind, id, &env, &org, &owner);
        let mut value: T = self.decrypt(&cipher, &aad)?;
        if change(&mut value) {
            let encoded = self.encrypt(&value, &aad)?;
            tx.execute(
                "UPDATE records SET value=?,revision=revision+1 WHERE kind=? AND id=?",
                params![encoded, kind, id],
            )?;
            and(&tx, &value)?;
        }
        tx.commit()?;
        Ok(Some(value))
    }
    pub fn delete(&self, kind: &str, id: &str) -> Result<()> {
        self.db.lock().map_err(|_| Error::internal())?.execute(
            "DELETE FROM records WHERE kind=? AND id=?",
            params![kind, id],
        )?;
        Ok(())
    }
    /// Remove a connection and all of its provider authority in one transaction.
    /// Its call records stay for Activity. The `erase` record says that they are still to
    /// be emptied: see `execution::forget_calls`.
    pub fn delete_connection(&self, connection_id: &str) -> Result<()> {
        let mut db = self.db.lock().map_err(|_| Error::internal())?;
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        self.delete_connection_records(
            &tx,
            connection_id,
            &[
                "credential",
                "grant",
                "policy",
                "oauth_attempt",
                "request",
                "tools",
                "own_app",
            ],
        )?;
        tx.execute(
            "DELETE FROM records WHERE kind='connection' AND id=?",
            [connection_id],
        )?;
        RawTx::new(&tx, self).insert("erase", connection_id, "", "", &connection_id.into())?;
        tx.commit()?;
        Ok(())
    }
    /// `(kind, id)` of every record of `kinds` whose owner column is `owner`.
    pub fn owned_by(&self, owner: &str, kinds: &[&str]) -> Result<Vec<(String, String)>> {
        let db = self.db.lock().map_err(|_| Error::internal())?;
        let mut statement =
            db.prepare("SELECT kind,id FROM records WHERE owner_id=? ORDER BY rowid")?;
        let rows = statement
            .query_map([owner], |r| {
                Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
            })?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        Ok(rows
            .into_iter()
            .filter(|(kind, _)| kinds.contains(&kind.as_str()))
            .collect())
    }
}

fn sealed_row(r: &crate::database::Row) -> rusqlite::Result<(String, Sealed)> {
    Ok((r.get(0)?, (r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)))
}

/// Record writes inside one transaction (see `Store::transaction`).
pub struct RawTx<'t, 'c> {
    tx: &'t Transaction<'c>,
    store: &'t Store,
}
impl<'t, 'c> RawTx<'t, 'c> {
    pub(crate) fn new(tx: &'t Transaction<'c>, store: &'t Store) -> Self {
        Self { tx, store }
    }
}
impl RawTx<'_, '_> {
    /// Insert a new record unless (`kind`, `id`) exists. Returns whether it was inserted.
    pub fn insert(
        &self,
        kind: &str,
        id: &str,
        org: &str,
        owner: &str,
        value: &serde_json::Value,
    ) -> Result<bool> {
        let cipher = self
            .store
            .encrypt(value, &Store::aad(kind, id, ENV, org, owner))?;
        Ok(self.tx.execute(
            "INSERT OR IGNORE INTO records(kind,id,environment,org_id,owner_id,value) VALUES(?,?,?,?,?,?)",
            params![kind, id, ENV, org, owner, cipher],
        )? == 1)
    }
    /// Replace the value of a record of `owner`. Fails when it no longer exists.
    pub fn replace<T: Serialize>(
        &self,
        kind: &str,
        id: &str,
        owner: &str,
        value: &T,
    ) -> Result<()> {
        let cipher = self
            .store
            .encrypt(value, &Store::aad(kind, id, ENV, owner, owner))?;
        match self.tx.execute(
            "UPDATE records SET value=?,revision=revision+1 WHERE kind=? AND id=? AND org_id=? AND owner_id=?",
            params![cipher, kind, id, owner, owner],
        )? {
            1 => Ok(()),
            _ => Err(Error::missing()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};
    use std::collections::HashSet;

    #[test]
    fn every_record_is_read_once_whatever_its_size() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(&dir.path().join("connect.sqlite"), &[7; 32]).unwrap();
        for i in 0..60 {
            let kind = if i % 10 == 0 { "other" } else { "call" };
            let size = if i % 20 == 5 { 4_000_000 } else { 10 };
            store
                .put(
                    kind,
                    &i.to_string(),
                    ENV,
                    "o",
                    "o",
                    None,
                    &(i, "x".repeat(size)),
                    None,
                )
                .unwrap();
        }
        let read = |kind| {
            let mut all = Vec::new();
            let add = |(i, _): (i32, String)| {
                all.push(i);
                Ok(true)
            };
            store.each(kind, add).unwrap();
            all
        };
        assert_eq!(read(None), (0..60).rev().collect::<Vec<_>>());
        let calls = (0..60).rev().filter(|i| i % 10 != 0).collect::<Vec<_>>();
        assert_eq!(read(Some("call")), calls);
    }
    fn resource(store: &Store, kind: &str, name: Option<&str>) -> (Value, bool) {
        store
            .create_public(
                kind,
                "test",
                "org",
                "owner",
                name,
                None,
                |id| json!({"id":id}),
            )
            .unwrap()
    }

    #[test]
    fn concurrent_resources_share_one_namespace_across_database_connections() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("test.sqlite");
        let stores = [
            Arc::new(Store::open(&path, &[7; 32]).unwrap()),
            Arc::new(Store::open(&path, &[7; 32]).unwrap()),
        ];
        let barrier = Arc::new(std::sync::Barrier::new(8));
        let threads: Vec<_> = (0..8)
            .map(|worker| {
                let store = stores[worker % 2].clone();
                let barrier = barrier.clone();
                std::thread::spawn(move || {
                    barrier.wait();
                    (0..25)
                        .map(|index| {
                            let kind = ["connection", "host", "call", "report"][index % 4];
                            let (value, created) = resource(&store, kind, None);
                            assert!(created);
                            value["id"].as_str().unwrap().to_owned()
                        })
                        .collect::<Vec<_>>()
                })
            })
            .collect();
        let ids: Vec<_> = threads
            .into_iter()
            .flat_map(|thread| thread.join().unwrap())
            .collect();
        assert_eq!(ids.len(), 200);
        assert_eq!(ids.iter().collect::<HashSet<_>>().len(), 200);
        assert!(ids.iter().all(|id| id.len() == 3));
        assert_eq!(
            stores[0]
                .db
                .lock()
                .unwrap()
                .query_row("SELECT count(*) FROM public_ids", [], |row| row
                    .get::<_, usize>(0),)
                .unwrap(),
            200
        );
    }

    #[test]
    fn deletion_cleanup_and_restart_never_reuse_committed_ids() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("test.sqlite");
        let store = Store::open(&path, &[7; 32]).unwrap();
        let old: Vec<String> = ["connection", "host", "call", "report"]
            .map(|kind| {
                resource(&store, kind, None).0["id"]
                    .as_str()
                    .unwrap()
                    .into()
            })
            .into();
        store.delete_connection(&old[0]).unwrap();
        store.delete("host", &old[1]).unwrap();
        store.delete("call", &old[2]).unwrap();
        drop(store);
        let store = Store::open(&path, &[7; 32]).unwrap();
        let new: Vec<String> = ["connection", "host", "call", "report"]
            .map(|kind| {
                resource(&store, kind, None).0["id"]
                    .as_str()
                    .unwrap()
                    .into()
            })
            .into();
        assert!(new.iter().all(|id| !old.contains(id)));
        assert_eq!(old.into_iter().chain(new).collect::<HashSet<_>>().len(), 8);
    }

    #[test]
    fn database_allocation_crosses_exact_width_boundary_and_rolls_back_failures() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(&dir.path().join("test.sqlite"), &[7; 32]).unwrap();
        // Simulate 62^3-2 already-consumed positions; exhaustive bijection is
        // tested separately, without writing 238,328 fsynced fixture records.
        store
            .db
            .lock()
            .unwrap()
            .execute(
                "UPDATE public_id_allocator SET cursor='ZZY' WHERE singleton=1",
                [],
            )
            .unwrap();
        let first = resource(&store, "connection", Some("taken")).0;
        assert_eq!(first["id"].as_str().unwrap().len(), 3);
        let failed = store.create_public(
            "connection",
            "test",
            "org",
            "owner",
            Some("taken"),
            None,
            |id| json!({"id":id}),
        );
        assert!(failed.is_err());
        let second = resource(&store, "connection", Some("another")).0;
        assert_eq!(second["id"].as_str().unwrap().len(), 3);
        assert_ne!(first["id"], second["id"]);
        assert_eq!(
            resource(&store, "report", None).0["id"]
                .as_str()
                .unwrap()
                .len(),
            4
        );
        store
            .db
            .lock()
            .unwrap()
            .execute(
                "UPDATE public_id_allocator SET cursor='ZZZZ' WHERE singleton=1",
                [],
            )
            .unwrap();
        assert_eq!(
            resource(&store, "host", None).0["id"]
                .as_str()
                .unwrap()
                .len(),
            4
        );
        assert_eq!(
            resource(&store, "call", None).0["id"]
                .as_str()
                .unwrap()
                .len(),
            5
        );
    }

    #[test]
    fn replay_mapping_is_atomic_private_and_persistent() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("test.sqlite");
        let stores = [
            Arc::new(Store::open(&path, &[7; 32]).unwrap()),
            Arc::new(Store::open(&path, &[7; 32]).unwrap()),
        ];
        let threads: Vec<_> = (0..8)
            .map(|worker| {
                let store = stores[worker % 2].clone();
                std::thread::spawn(move || {
                    store
                        .create_public(
                            "call",
                            "test",
                            "org",
                            "owner",
                            None,
                            Some("private-scoped-hash"),
                            |id| json!({"id":id,"fingerprint":"same"}),
                        )
                        .unwrap()
                })
            })
            .collect();
        let results: Vec<_> = threads
            .into_iter()
            .map(|thread| thread.join().unwrap())
            .collect();
        assert_eq!(results.iter().filter(|(_, created)| *created).count(), 1);
        assert!(results.iter().all(|(value, _)| value == &results[0].0));
        let id = results[0].0["id"].as_str().unwrap().to_owned();
        assert_eq!(id.len(), 3);
        drop(stores);
        let store = Store::open(&path, &[7; 32]).unwrap();
        let (replayed, created) = store
            .create_public::<Value>(
                "call",
                "test",
                "org",
                "owner",
                None,
                Some("private-scoped-hash"),
                |_| panic!("replay must not dispatch a new call"),
            )
            .unwrap();
        assert!(!created);
        assert_eq!(replayed["id"], id);
        store.delete("call", &id).unwrap();
        let (fresh, created) = store
            .create_public(
                "call",
                "test",
                "org",
                "owner",
                None,
                Some("private-scoped-hash"),
                |id| json!({"id":id}),
            )
            .unwrap();
        assert!(created);
        assert_ne!(fresh["id"], id);
    }

    #[test]
    fn erased_values_leave_the_database_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("test.sqlite");
        let store = Store::open(&path, &[7; 32]).unwrap();
        let put = |value: &str| {
            store
                .put("call", "id", ENV, "o", "o", None, &json!(value), None)
                .unwrap()
        };
        put(&"mail ".repeat(20_000));
        let db = || store.db.lock().unwrap();
        let cipher: String = db()
            .query_row("SELECT value FROM records", [], |r| r.get(0))
            .unwrap();
        // The end of a long value: it lies in pages that the short one frees.
        let kept = || {
            db().query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |r| {
                r.get::<_, i64>(0)
            })
            .unwrap();
            let tail = &cipher.as_bytes()[cipher.len() - 500..];
            std::fs::read(&path)
                .unwrap()
                .windows(tail.len())
                .any(|bytes| bytes == tail)
        };
        assert!(kept());
        put("");
        assert!(!kept(), "backups copy freed pages too");
    }

    #[test]
    fn connection_deletion_removes_only_its_credentials_and_grants_atomically() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(&dir.path().join("test.sqlite"), &[7; 32]).unwrap();
        for connection in ["delete", "keep"] {
            store
                .put(
                    "connection",
                    connection,
                    "production",
                    "org",
                    "owner",
                    None,
                    &json!({"id":connection}),
                    None,
                )
                .unwrap();
            for kind in ["credential", "grant", "policy", "oauth_attempt"] {
                let id = format!("{connection}-{kind}");
                store
                    .put(
                        kind,
                        &id,
                        "production",
                        "org",
                        "owner",
                        None,
                        &json!({"connection_id":connection,"secret":"protected-fixture"}),
                        None,
                    )
                    .unwrap();
                if kind == "credential" {
                    store
                        .put(
                            "account_epoch",
                            &id,
                            "production",
                            "org",
                            "owner",
                            None,
                            &3,
                            None,
                        )
                        .unwrap();
                }
            }
        }
        store.delete_connection("delete").unwrap();
        assert!(
            store
                .get::<Value>("connection", "delete")
                .unwrap()
                .is_none()
        );
        assert!(store.get::<Value>("connection", "keep").unwrap().is_some());
        for kind in ["credential", "grant", "policy", "oauth_attempt"] {
            assert!(
                store
                    .get::<Value>(kind, &format!("delete-{kind}"))
                    .unwrap()
                    .is_none()
            );
            assert!(
                store
                    .get::<Value>(kind, &format!("keep-{kind}"))
                    .unwrap()
                    .is_some()
            );
        }
        assert!(
            store
                .get::<i64>("account_epoch", "delete-credential")
                .unwrap()
                .is_none()
        );
        let raw = std::fs::read(dir.path().join("test.sqlite")).unwrap();
        assert!(
            !raw.windows(b"protected-fixture".len())
                .any(|b| b == b"protected-fixture")
        );
    }
}
