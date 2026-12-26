//! `move-data`: copies this service's SQLite database into PostgreSQL and compares both.
//!
//! The old folder is only read. In PostgreSQL everything happens in one transaction, which
//! stays only when both sides are the same. Rows that no `move-data` put there are never
//! removed. The output never holds a value, a name, an id or
//! an address. Error texts of the libraries can quote them, so only their codes are shown.
use crate::{
    database::postgres_client,
    postgres_store::{RUNNING, SCHEMA, SERVED},
    public_ids::Cursor,
    store::{KEY_CHECK, Store},
};
use anyhow::{Context, Result, anyhow, bail, ensure};
use postgres::{
    binary_copy::BinaryCopyInWriter,
    fallible_iterator::FallibleIterator,
    types::{FromSql, IsNull, ToSql, Type},
};
use rusqlite::{OpenFlags, types::ValueRef};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    io::Write,
    path::{Path, PathBuf},
    time::SystemTime,
};

#[cfg(test)]
mod tests;

#[derive(clap::Args)]
pub struct Options {
    /// The folder with connect.sqlite (and master.key, unless CONNECT_MASTER_KEY is set).
    #[arg(long, value_name = "FOLDER")]
    pub from: PathBuf,
    /// Only read and check the old database. Changes nothing and needs no DATABASE_URL.
    #[arg(long)]
    pub check: bool,
}

pub fn run(options: Options) -> Result<()> {
    let setting = |name| std::env::var(name).ok().filter(|v| !v.trim().is_empty());
    let database = setting("DATABASE_URL");
    ensure!(
        options.check || database.is_some(),
        "DATABASE_URL is not set. To only check the old database, add --check."
    );
    move_data(
        &options.from,
        setting("CONNECT_MASTER_KEY"),
        database.as_deref().filter(|_| !options.check),
        &mut std::io::stdout().lock(),
    )
}

/// Without `database` it only checks the old side.
fn move_data(
    folder: &Path,
    key: Option<String>,
    database: Option<&str>,
    out: &mut impl Write,
) -> Result<()> {
    let key = master_key(folder, key)?;
    let old = Old::open(folder)?;
    let sums = old.check(&key)?;
    for (table, sum) in TABLES.iter().zip(&sums) {
        let hash = hex::encode(&sum.hash[..6]);
        writeln!(out, "{:<24} {:>9} rows  {hash}", table.name, sum.rows)?;
        for (kind, records) in &sum.kinds {
            writeln!(out, "  {kind:<22} {records:>9}")?;
        }
    }
    let done = match database {
        None => {
            "Everything can be moved, and every record opens with this key. Nothing was written."
        }
        Some(url) => {
            let mut client = postgres_client(url).map_err(|_| {
                anyhow!("PostgreSQL did not accept the connection. Check DATABASE_URL, the network and the file that sslrootcert names.")
            })?;
            if old.copy_to(&mut client, &key, &sums)? {
                "PostgreSQL now holds exactly the same, and every record opens with this key."
            } else {
                "PostgreSQL already held exactly the same. Nothing was changed."
            }
        }
    };
    writeln!(out, "{done}")?;
    if database.is_some() && old.went_on() {
        writeln!(
            out,
            "The old server still writes: newer changes are not in this copy. For the last copy, stop it first."
        )?;
    }
    Ok(())
}

/// The key the server of that folder uses: the setting, else its file.
fn master_key(folder: &Path, setting: Option<String>) -> Result<[u8; 32]> {
    match setting {
        Some(text) => hex::decode(text)
            .ok()
            .and_then(|bytes| bytes.try_into().ok())
            .context("CONNECT_MASTER_KEY must be 64 hexadecimal characters."),
        None => std::fs::read(folder.join("master.key"))
            .ok()
            .and_then(|bytes| bytes.try_into().ok())
            .context("There is no key: set CONNECT_MASTER_KEY, or put the server's master.key (32 bytes) in the folder."),
    }
}

#[derive(Clone, Copy)]
enum Kind {
    Text,
    Integer,
    Blob,
}
struct Column {
    name: &'static str,
    kind: Kind,
    null: bool,
    indexed: bool,
}
impl Column {
    const fn or_null(mut self) -> Self {
        self.null = true;
        self
    }
}
const fn column(name: &'static str, kind: Kind, indexed: bool) -> Column {
    Column {
        name,
        kind,
        null: false,
        indexed,
    }
}
const fn indexed(name: &'static str) -> Column {
    column(name, Kind::Text, true)
}
const fn text(name: &'static str) -> Column {
    column(name, Kind::Text, false)
}
const fn integer(name: &'static str) -> Column {
    column(name, Kind::Integer, false)
}
struct Table {
    name: &'static str,
    /// How many of the first columns are the primary key, which gives the fixed order.
    keys: usize,
    columns: &'static [Column],
}
impl Table {
    fn list(&self) -> String {
        let names: Vec<_> = self.columns.iter().map(|c| c.name).collect();
        names.join(",")
    }
    /// SQLite sorts text by its bytes; `collate` makes PostgreSQL do the same.
    fn order(&self, collate: &str) -> String {
        let keys = self.columns[..self.keys].iter().map(|c| match c.kind {
            Kind::Text => format!("{}{collate}", c.name),
            _ => c.name.into(),
        });
        keys.collect::<Vec<_>>().join(",")
    }
}

/// Every table of the old database, each after the tables it points at.
static TABLES: &[Table] = &[
    Table {
        name: "records",
        keys: 2,
        columns: &[
            indexed("kind"),
            indexed("id"),
            indexed("environment"),
            indexed("org_id"),
            indexed("owner_id"),
            text("value"),
            indexed("name").or_null(),
            integer("revision"),
            // Hidden in SQLite. Lists are sorted by it.
            integer("rowid"),
        ],
    },
    Table {
        name: "public_id_allocator",
        keys: 1,
        columns: &[
            integer("singleton"),
            text("cursor"),
            column("seed", Kind::Blob, false),
        ],
    },
    Table {
        name: "public_ids",
        keys: 1,
        columns: &[indexed("id")],
    },
    Table {
        name: "public_id_replays",
        keys: 2,
        columns: &[indexed("kind"), indexed("replay_key"), text("id")],
    },
    Table {
        name: "accounts",
        keys: 1,
        columns: &[
            indexed("uuid"),
            text("kind"),
            text("id"),
            text("display_name"),
            text("pfp_url").or_null(),
            text("status"),
            indexed("custodian_uuid").or_null(),
            text("custodian_id").or_null(),
            integer("version"),
            integer("revoked_before"),
            integer("synced_at_ms"),
            integer("looked_up_at"),
            text("last_fid").or_null(),
            integer("updated_at"),
            integer("signed_in_at"),
        ],
    },
    Table {
        name: "accounts_webhook_events",
        keys: 1,
        columns: &[
            indexed("event_id"),
            text("event_type"),
            integer("occurred_at_ms").or_null(),
            integer("received_at"),
        ],
    },
    Table {
        name: "silicon_allowances",
        keys: 2,
        columns: &[
            indexed("silicon_uuid"),
            indexed("account_uuid"),
            text("created_by"),
            integer("created_at"),
        ],
    },
];
/// What running copies share, and nobody misses once they stopped: `migrate` finds the calls
/// that were not over again. These tables are not copied.
const NOT_COPIED: [&str; 3] = ["pending_calls", "short_lived", "limits"];
/// The name in `metadata` of when `move-data` last copied into this database.
const MOVED: &str = "moved_at";
/// PostgreSQL refuses an index entry of more than 2,704 bytes.
const LONGEST_INDEX_ENTRY: usize = 2600;

/// One value as both databases hold it. It borrows, because a result can be 20 MB.
#[derive(Debug)]
enum Cell<'a> {
    Null,
    Integer(i64),
    Text(&'a str),
    Blob(&'a [u8]),
}
impl<'a> Cell<'a> {
    /// SQLite accepts any type in any column. What PostgreSQL would refuse is an error here.
    fn old(column: &Column, value: ValueRef<'a>) -> std::result::Result<Self, &'static str> {
        match (value, column.kind) {
            (ValueRef::Null, _) if column.null => Ok(Self::Null),
            (ValueRef::Null, _) => Err("no value"),
            (ValueRef::Integer(v), Kind::Integer) => Ok(Self::Integer(v)),
            (ValueRef::Blob(v), Kind::Blob) => Ok(Self::Blob(v)),
            (ValueRef::Text(v), Kind::Text) => match std::str::from_utf8(v) {
                Err(_) => Err("text that is not UTF-8"),
                Ok(v) if v.contains('\0') => Err("text with a zero byte"),
                Ok(v) => Ok(Self::Text(v)),
            },
            _ => Err("a value of the wrong type"),
        }
    }
    fn text(&self) -> &'a str {
        match self {
            Self::Text(text) => text,
            _ => "",
        }
    }
}
impl ToSql for Cell<'_> {
    fn to_sql(
        &self,
        ty: &Type,
        out: &mut bytes::BytesMut,
    ) -> std::result::Result<IsNull, Box<dyn std::error::Error + Sync + Send>> {
        match self {
            Self::Null => Ok(IsNull::Yes),
            Self::Integer(v) => v.to_sql(ty, out),
            Self::Text(v) => v.to_sql(ty, out),
            Self::Blob(v) => v.to_sql(ty, out),
        }
    }
    fn accepts(_: &Type) -> bool {
        true
    }
    postgres::types::to_sql_checked!();
}
impl<'a> FromSql<'a> for Cell<'a> {
    fn from_sql(
        ty: &Type,
        raw: &'a [u8],
    ) -> std::result::Result<Self, Box<dyn std::error::Error + Sync + Send>> {
        match *ty {
            Type::INT8 => i64::from_sql(ty, raw).map(Self::Integer),
            Type::BYTEA => Ok(Self::Blob(raw)),
            _ => <&str>::from_sql(ty, raw).map(Self::Text),
        }
    }
    fn from_sql_null(
        _: &Type,
    ) -> std::result::Result<Self, Box<dyn std::error::Error + Sync + Send>> {
        Ok(Self::Null)
    }
    fn accepts(_: &Type) -> bool {
        true
    }
}

/// The column whose text makes a row too long for PostgreSQL's indexes.
fn too_long(table: &Table, row: &[Cell]) -> Option<&'static str> {
    let texts = row.iter().zip(table.columns).filter(|(_, c)| c.indexed);
    let sizes: Vec<_> = texts.map(|(v, c)| (v.text().len(), c.name)).collect();
    let all: usize = sizes.iter().map(|(size, _)| size).sum();
    (all > LONGEST_INDEX_ENTRY).then(|| sizes.iter().max().map_or("", |&(_, name)| name))
}

#[derive(Clone, PartialEq)]
struct Sum {
    rows: u64,
    hash: [u8; 32],
    /// How many records of each kind.
    kinds: BTreeMap<String, u64>,
}
/// Counts and hashes the rows of one table, and opens its records.
struct Reader<'k> {
    key: &'k [u8; 32],
    rows: u64,
    hash: Sha256,
    kinds: BTreeMap<String, u64>,
    closed: BTreeMap<String, u64>,
}
impl<'k> Reader<'k> {
    fn new(key: &'k [u8; 32]) -> Self {
        Self {
            key,
            rows: 0,
            hash: Sha256::new(),
            kinds: BTreeMap::new(),
            closed: BTreeMap::new(),
        }
    }
    /// A type and a length before each value: no two different rows give the same bytes.
    fn add(&mut self, table: &Table, row: &[Cell]) {
        for cell in row {
            let number;
            let (tag, bytes): (u8, &[u8]) = match cell {
                Cell::Null => (0, &[]),
                Cell::Integer(v) => {
                    number = v.to_be_bytes();
                    (1, &number)
                }
                Cell::Text(v) => (2, v.as_bytes()),
                Cell::Blob(v) => (3, v),
            };
            self.hash.update([tag]);
            self.hash.update((bytes.len() as u64).to_be_bytes());
            self.hash.update(bytes);
        }
        self.rows += 1;
        if table.name == "records"
            && let [kind, id, environment, org, owner, value, ..] = row
        {
            let [kind, id, environment, org, owner] =
                [kind, id, environment, org, owner].map(Cell::text);
            *self.kinds.entry(kind.into()).or_default() += 1;
            let aad = Store::aad(kind, id, environment, org, owner);
            if !Store::opens(self.key, value.text(), &aad) {
                *self.closed.entry(kind.into()).or_default() += 1;
            }
        }
    }
    fn sum(&self) -> Sum {
        Sum {
            rows: self.rows,
            hash: self.hash.clone().finalize().into(),
            kinds: self.kinds.clone(),
        }
    }
    fn all_open(&self, side: &str) -> Result<()> {
        let kinds = self
            .closed
            .iter()
            .map(|(kind, n)| format!("{n} of kind {kind}"));
        ensure!(
            self.closed.is_empty(),
            "Records that do not open with this key in {side}: {}. Is it the key of this database?",
            kinds.collect::<Vec<_>>().join(", ")
        );
        Ok(())
    }
}

fn unreadable(error: rusqlite::Error) -> anyhow::Error {
    let code = error.sqlite_error().map_or(0, |e| e.extended_code);
    anyhow!("The old database could not be read (SQLite error {code}).")
}
fn refused(error: postgres::Error) -> anyhow::Error {
    let code = error.code().map_or("connection lost", |c| c.code());
    anyhow!("PostgreSQL stopped the move ({code}). Nothing was changed there.")
}

struct Old {
    db: rusqlite::Connection,
    file: PathBuf,
    /// Set when SQLite reads without locks: how the file looked at the start.
    alone: Option<Look>,
    /// SQLite's number for the state this transaction reads.
    version: i64,
}
type Look = (Option<u64>, u64, Option<SystemTime>);

fn beside(file: &Path, ending: &str) -> PathBuf {
    let mut name = file.as_os_str().to_owned();
    name.push(ending);
    name.into()
}
fn size(file: &Path) -> Option<u64> {
    std::fs::metadata(file).ok().map(|m| m.len())
}
fn look(file: &Path) -> Look {
    let main = std::fs::metadata(file).ok();
    (
        size(&beside(file, "-wal")).filter(|&size| size > 0),
        main.as_ref().map_or(0, |m| m.len()),
        main.and_then(|m| m.modified().ok()),
    )
}

/// Another number after every change that another connection made.
fn data_version(db: &rusqlite::Connection) -> rusqlite::Result<i64> {
    db.query_row("PRAGMA data_version", [], |r| r.get(0))
}

impl Old {
    /// Opens the file and starts the one read transaction. A normal open would create `-wal`
    /// and `-shm` beside the file, also when it only reads. So there are two ways:
    /// - Both files exist: a server still runs, or was killed. SQLite uses them as they are.
    /// - No changes wait in `-wal`: the server ended well, and the one file holds everything.
    fn open(folder: &Path) -> Result<Self> {
        let file = std::fs::canonicalize(folder.join("connect.sqlite")).map_err(|_| {
            anyhow!("There is no connect.sqlite in the folder, or it cannot be read.")
        })?;
        ensure!(
            size(&beside(&file, "-journal")).unwrap_or(0) == 0,
            "connect.sqlite-journal shows an unfinished write. Start and stop the old server once, then try again."
        );
        let shared =
            size(&beside(&file, "-wal")).is_some() && size(&beside(&file, "-shm")).is_some();
        let now = look(&file);
        ensure!(
            shared || now.0.is_none(),
            "connect.sqlite-wal holds changes, but connect.sqlite-shm is missing. Copy all three files together."
        );
        let mut address = url::Url::from_file_path(&file)
            .map_err(|_| anyhow!("The path of the folder cannot be used."))?;
        address.set_query(Some(if shared {
            "readonly_shm=1"
        } else {
            "immutable=1"
        }));
        let db = rusqlite::Connection::open_with_flags(
            address.as_str(),
            OpenFlags::SQLITE_OPEN_READ_ONLY
                | OpenFlags::SQLITE_OPEN_URI
                | OpenFlags::SQLITE_OPEN_NO_MUTEX,
        )
        .map_err(unreadable)?;
        db.busy_timeout(std::time::Duration::from_secs(10))
            .and_then(|()| {
                db.execute_batch("PRAGMA query_only=ON; PRAGMA temp_store=MEMORY; BEGIN")
            })
            .map_err(unreadable)?;
        let version = data_version(&db).map_err(unreadable)?;
        Ok(Self {
            db,
            file,
            alone: (!shared).then_some(now),
            version,
        })
    }
    /// Ends the read transaction, so that a server that still runs can shorten its `-wal`
    /// file again.
    fn let_go(&self) -> rusqlite::Result<()> {
        match self.db.is_autocommit() {
            true => Ok(()),
            false => self.db.execute_batch("ROLLBACK"),
        }
    }
    /// Whether somebody wrote since the read transaction began, as far as SQLite can tell.
    fn went_on(&self) -> bool {
        // A standalone backup has no other SQLite connection; its file check is enough.
        if self.alone.is_some() {
            return false;
        }
        let now = self.let_go().and_then(|()| data_version(&self.db));
        !now.is_ok_and(|now| now == self.version)
    }

    fn number(&self, sql: &str) -> Result<i64> {
        self.db.query_row(sql, [], |r| r.get(0)).map_err(unreadable)
    }
    fn names(&self, sql: &str) -> Result<Vec<String>> {
        let mut statement = self.db.prepare(sql).map_err(unreadable)?;
        let names = statement.query_map([], |r| r.get(0)).map_err(unreadable)?;
        names.collect::<rusqlite::Result<_>>().map_err(unreadable)
    }

    /// Everything that could go wrong is found here, before PostgreSQL is touched.
    fn check(&self, key: &[u8; 32]) -> Result<Vec<Sum>> {
        let health: String = self
            .db
            .query_row("PRAGMA integrity_check(1)", [], |r| r.get(0))
            .map_err(unreadable)?;
        ensure!(
            health == "ok",
            "SQLite says that the old database is damaged."
        );
        self.check_shape()?;
        let mut odd = BTreeMap::new();
        let mut readers = Vec::new();
        for table in TABLES {
            let mut reader = Reader::new(key);
            self.each(table, |row| {
                let mut cells = Vec::with_capacity(row.len());
                for (cell, column) in row.into_iter().zip(table.columns) {
                    match cell {
                        Ok(cell) => cells.push(cell),
                        Err(what) => *odd.entry((table.name, column.name, what)).or_insert(0) += 1,
                    }
                }
                if cells.len() == table.columns.len() {
                    if let Some(column) = too_long(table, &cells) {
                        *odd.entry((table.name, column, "text too long for an index"))
                            .or_insert(0) += 1;
                    }
                    reader.add(table, &cells);
                }
                Ok(())
            })?;
            readers.push(reader);
        }
        if !odd.is_empty() {
            let lines = odd.iter().map(|((table, column, what), rows)| {
                format!("table {table}, column {column}: {what} in {rows} rows")
            });
            bail!(
                "PostgreSQL cannot hold these values as they are: {}.",
                lines.collect::<Vec<_>>().join("; ")
            );
        }
        let lost = self.number("SELECT count(*) FROM public_id_replays p WHERE NOT EXISTS(SELECT 1 FROM records r WHERE r.kind=p.kind AND r.id=p.id)")?;
        ensure!(
            lost == 0,
            "table public_id_replays, column id: {lost} rows point at a record that is not there."
        );
        let cursors = self.names(
            "SELECT cursor FROM public_id_allocator WHERE singleton=1 AND length(seed)=32",
        )?;
        ensure!(
            matches!(&cursors[..], [cursor] if Cursor::parse(cursor).is_ok()),
            "table public_id_allocator does not hold its one row."
        );
        readers
            .iter()
            .try_for_each(|r| r.all_open("the old database"))?;
        let sums: Vec<_> = readers.iter().map(Reader::sum).collect();
        ensure!(
            sums[0].rows > 0,
            "The old database has no records. Is this the right folder?"
        );
        self.unchanged()?;
        Ok(sums)
    }
    /// No table and no column may hold something that this command would leave behind.
    fn check_shape(&self) -> Result<()> {
        let quoted = |name: &str| format!("\"{}\"", name.replace('"', "\"\""));
        let found = self.names(
            "SELECT name FROM sqlite_schema WHERE type='table' AND substr(name,1,7)<>'sqlite_'",
        )?;
        for name in &found {
            if TABLES.iter().any(|t| t.name == name) || NOT_COPIED.contains(&&**name) {
                continue;
            }
            let rows = self.number(&format!("SELECT count(*) FROM {}", quoted(name)))?;
            ensure!(rows == 0, "Unknown table {name} with {rows} rows.");
        }
        for table in TABLES {
            let name = table.name;
            ensure!(
                found.iter().any(|n| n == name),
                "The old database has no table {name}."
            );
            let columns = self.names(&format!("SELECT name FROM pragma_table_xinfo('{name}')"))?;
            for column in table.columns.iter().map(|c| c.name) {
                ensure!(
                    column == "rowid" || columns.iter().any(|c| c == column),
                    "table {name} has no column {column}."
                );
            }
            for column in &columns {
                if table.columns.iter().any(|c| c.name == column) {
                    continue;
                }
                let rows = self.number(&format!("SELECT count({}) FROM {name}", quoted(column)))?;
                ensure!(
                    rows == 0,
                    "table {name}, unknown column {column}: a value in {rows} rows."
                );
            }
        }
        Ok(())
    }
    /// SQLite takes no locks when it reads one file alone, so a server that started
    /// meanwhile shows only in the file.
    fn unchanged(&self) -> Result<()> {
        ensure!(
            self.alone.is_none_or(|before| before == look(&self.file)),
            "The old database changed while it was read. Stop the old server and try again."
        );
        Ok(())
    }

    fn each(
        &self,
        table: &Table,
        mut row: impl FnMut(Vec<std::result::Result<Cell<'_>, &'static str>>) -> Result<()>,
    ) -> Result<()> {
        let (list, name, order) = (table.list(), table.name, table.order(""));
        let sql = format!("SELECT {list} FROM {name} ORDER BY {order}");
        let mut statement = self.db.prepare(&sql).map_err(unreadable)?;
        let mut rows = statement.query([]).map_err(unreadable)?;
        while let Some(found) = rows.next().map_err(unreadable)? {
            let cells =
                table.columns.iter().enumerate().map(|(i, column)| {
                    Ok(Cell::old(column, found.get_ref(i).map_err(unreadable)?))
                });
            row(cells.collect::<Result<_>>()?)?;
        }
        Ok(())
    }

    /// Returns whether anything had to change.
    fn copy_to(&self, client: &mut postgres::Client, key: &[u8; 32], sums: &[Sum]) -> Result<bool> {
        let mut tx = client.transaction().map_err(refused)?;
        prepare(&mut tx, key)?;
        let mut now = read_back(&mut tx, key)?;
        let copy = now.iter().map(Reader::sum).ne(sums.iter().cloned());
        if copy {
            // Everything anew instead of row by row: names and list positions are unique, and
            // could stand in each other's way for a moment.
            let names: Vec<_> = TABLES.iter().map(|t| t.name).chain(NOT_COPIED).collect();
            tx.batch_execute(&format!("TRUNCATE {}", names.join(",")))
                .map_err(refused)?;
            // Without its revision no server starts before `migrate` went through the copy.
            tx.execute("DELETE FROM metadata WHERE name='revision'", &[])
                .map_err(refused)?;
            tx.execute(
                "INSERT INTO metadata(name,value) VALUES($1,extract(epoch FROM now())::bigint::text) ON CONFLICT(name) DO UPDATE SET value=excluded.value",
                &[&MOVED],
            )
            .map_err(refused)?;
            for table in TABLES {
                self.write(&mut tx, table)?;
            }
            self.let_go().map_err(unreadable)?;
            now = read_back(&mut tx, key)?;
        }
        for ((table, old), new) in TABLES.iter().zip(sums).zip(&now) {
            let (name, before, after) = (table.name, old.rows, new.rows);
            ensure!(
                before == after,
                "table {name} has {before} rows in the old database and {after} in PostgreSQL. Nothing was changed there."
            );
            ensure!(
                *old == new.sum(),
                "table {name} is not the same in PostgreSQL, although both have {before} rows. Nothing was changed there."
            );
            new.all_open("PostgreSQL")?;
        }
        let moved = place_after_last(&mut tx)?;
        self.unchanged()?;
        tx.commit().map_err(|_| {
            anyhow!("The connection broke at the last step. Run move-data again: it changes nothing if the copy is complete.")
        })?;
        Ok(copy || moved)
    }
    fn write(&self, tx: &mut postgres::Transaction, table: &Table) -> Result<()> {
        let types: Vec<_> = table
            .columns
            .iter()
            .map(|column| match column.kind {
                Kind::Text => Type::TEXT,
                Kind::Integer => Type::INT8,
                Kind::Blob => Type::BYTEA,
            })
            .collect();
        let sql = format!("COPY {}({}) FROM STDIN BINARY", table.name, table.list());
        let mut writer = BinaryCopyInWriter::new(tx.copy_in(&sql).map_err(refused)?, &types);
        self.each(table, |row| {
            let cells = row.into_iter().collect::<std::result::Result<Vec<_>, _>>();
            let cells = cells.map_err(|what| anyhow!("table {}: {what}.", table.name))?;
            writer.write_raw(cells).map_err(refused)
        })?;
        writer.finish().map_err(refused)?;
        Ok(())
    }
}

/// Makes the tables, keeps everybody else out, and stops when this is not the time to copy.
fn prepare(tx: &mut postgres::Transaction, key: &[u8; 32]) -> Result<()> {
    tx.batch_execute("SET LOCAL statement_timeout=0; SET LOCAL idle_in_transaction_session_timeout=0; SET LOCAL lock_timeout='10s'")
        .map_err(refused)?;
    let first: bool = tx
        .query_one(
            "SELECT pg_try_advisory_xact_lock(1929374771, 1836021349)",
            &[],
        )
        .map_err(refused)?
        .get(0);
    ensure!(first, "Another move-data runs on this PostgreSQL database.");
    tx.batch_execute("CREATE SCHEMA IF NOT EXISTS connect; REVOKE ALL ON SCHEMA connect FROM PUBLIC; SET LOCAL search_path=connect,pg_catalog")
        .map_err(refused)?;
    tx.batch_execute(SCHEMA).map_err(refused)?;
    tx.batch_execute(RUNNING).map_err(refused)?;
    tx.batch_execute("REVOKE ALL ON ALL TABLES IN SCHEMA connect FROM PUBLIC")
        .map_err(refused)?;
    let names: Vec<_> = TABLES.iter().map(|t| t.name).chain(NOT_COPIED).collect();
    tx.batch_execute(&format!(
        "LOCK TABLE metadata,{} IN EXCLUSIVE MODE",
        names.join(",")
    ))
    .map_err(refused)?;
    let mut noted = |name: &str| -> Result<Option<String>> {
        let row = tx.query_opt("SELECT value FROM metadata WHERE name=$1", &[&name]);
        Ok(row.map_err(refused)?.map(|row| row.get(0)))
    };
    ensure!(
        noted(SERVED)?.is_none(),
        "A server already worked on this PostgreSQL database, so it holds newer data than the old one. Nothing was changed there."
    );
    if let Some(marker) = noted(KEY_CHECK.0)? {
        ensure!(
            Store::opens(key, &marker, KEY_CHECK.1),
            "This PostgreSQL database belongs to another master key. Nothing was changed there."
        );
    }
    if noted(MOVED)?.is_none() {
        // Servers before `served_at` left no other sign that their records are in here.
        for name in names {
            let sql = format!("SELECT EXISTS(SELECT 1 FROM {name})");
            let filled: bool = tx.query_one(&sql, &[]).map_err(refused)?.get(0);
            ensure!(
                !filled,
                "This PostgreSQL database already holds data that move-data did not put there. Use a new, empty database. Nothing was changed there."
            );
        }
    }
    Ok(())
}
fn read_back<'k>(tx: &mut postgres::Transaction, key: &'k [u8; 32]) -> Result<Vec<Reader<'k>>> {
    let read = |table: &Table| {
        let (list, name) = (table.list(), table.name);
        let order = table.order(" COLLATE \"C\"");
        let sql = format!("SELECT {list} FROM {name} ORDER BY {order}");
        let mut rows = tx.query_raw(&sql, [] as [i64; 0]).map_err(refused)?;
        let mut reader = Reader::new(key);
        while let Some(row) = rows.next().map_err(refused)? {
            let cells = (0..row.len()).map(|i| row.try_get(i).map_err(refused));
            reader.add(table, &cells.collect::<Result<Vec<Cell>>>()?);
        }
        Ok(reader)
    };
    TABLES.iter().map(read).collect()
}
/// New records must come after all copied ones in every list. Unlike `setval`, this is part
/// of the transaction.
fn place_after_last(tx: &mut postgres::Transaction) -> Result<bool> {
    let row = tx
        .query_one("SELECT (SELECT coalesce(max(rowid),0) FROM records),last_value+is_called::int FROM records_rowid_seq", &[])
        .map_err(refused)?;
    let (last, next): (i64, i64) = (row.get(0), row.get(1));
    if next > last {
        return Ok(false);
    }
    tx.batch_execute(&format!(
        "ALTER SEQUENCE records_rowid_seq RESTART WITH {}",
        last + 1
    ))
    .map_err(refused)?;
    Ok(true)
}
