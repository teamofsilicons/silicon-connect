//! The store's deliberately small SQL boundary: SQLite, or PostgreSQL in a private schema.
//! Each PostgreSQL connection belongs to a thread of its own, so callers may be inside a
//! Tokio runtime. There is no cache, shadow SQLite database or async writeback.
use postgres_native_tls::MakeTlsConnector;
use rusqlite::{
    Result, ToSql,
    types::{FromSql, ToSqlOutput, Value, ValueRef},
};
use std::{
    cell::Cell,
    collections::HashMap,
    marker::PhantomData,
    ops::{Deref, DerefMut},
    path::Path,
    sync::{Condvar, Mutex, mpsc},
    time::Duration,
};

/// Settings of every session. A copy that disappears gives up its locks and its open
/// transaction within half a minute, also when its computer vanished without a word.
pub(crate) const SESSION: &str = "SET statement_timeout='30s'; SET idle_in_transaction_session_timeout='15s'; SET tcp_keepalives_idle=15; SET tcp_keepalives_interval=5; SET tcp_keepalives_count=3; SET search_path=connect,pg_catalog;";
/// Every transaction that writes starts like this, in every copy. So they run one after
/// the other, exactly as with SQLite's single writer: what one read is still true when it
/// writes, also for a record that does not exist yet.
const WRITE: &str = "BEGIN; SELECT pg_advisory_xact_lock(1929374771, 1296257092)";
/// How long somebody waits for a free connection before the request fails.
const PATIENCE: Duration = Duration::from_secs(10);

/// The connections of this copy to its database: one for SQLite.
pub struct Pool {
    idle: Mutex<Vec<Connection>>,
    returned: Condvar,
}
/// A connection somebody uses. It cannot be kept across an `await` (it must stay on its
/// thread), and nobody gets a second one while they have one: that could stop a whole copy.
pub struct Lease<'a> {
    connection: Option<Connection>,
    pool: &'a Pool,
    stays_on_its_thread: PhantomData<*const ()>,
}
thread_local!(static HAS_ONE: Cell<bool> = const { Cell::new(false) });
impl Pool {
    pub fn new(connections: Vec<Connection>) -> Self {
        Self {
            idle: Mutex::new(connections),
            returned: Condvar::new(),
        }
    }
    pub fn lock(&self) -> Result<Lease<'_>> {
        if HAS_ONE.get() {
            tracing::error!("A second database connection was wanted while holding one");
            return Err(rusqlite::Error::InvalidQuery);
        }
        let free = || self.idle.lock().unwrap_or_else(|e| e.into_inner());
        let mut connection = free().pop();
        if connection.is_none() {
            connection = waiting(|| {
                let (mut idle, _) = self
                    .returned
                    .wait_timeout_while(free(), PATIENCE, |idle| idle.is_empty())
                    .unwrap_or_else(|e| e.into_inner());
                idle.pop()
            });
        }
        if connection.is_none() {
            tracing::error!("No database connection became free in time");
            return Err(rusqlite::Error::InvalidQuery);
        }
        HAS_ONE.set(true);
        Ok(Lease {
            connection,
            pool: self,
            stays_on_its_thread: PhantomData,
        })
    }
}
impl Deref for Lease<'_> {
    type Target = Connection;
    fn deref(&self) -> &Connection {
        self.connection.as_ref().expect("held until dropped")
    }
}
impl DerefMut for Lease<'_> {
    fn deref_mut(&mut self) -> &mut Connection {
        self.connection.as_mut().expect("held until dropped")
    }
}
impl Drop for Lease<'_> {
    fn drop(&mut self) {
        HAS_ONE.set(false);
        let mut idle = self.pool.idle.lock().unwrap_or_else(|e| e.into_inner());
        idle.extend(self.connection.take());
        self.pool.returned.notify_one();
    }
}
/// Run something that waits. The other work of a runtime's thread moves on meanwhile.
fn waiting<T>(f: impl FnOnce() -> T) -> T {
    use tokio::runtime::{Handle, RuntimeFlavor};
    match Handle::try_current() {
        Ok(runtime) if runtime.runtime_flavor() == RuntimeFlavor::MultiThread => {
            tokio::task::block_in_place(f)
        }
        _ => f(),
    }
}

pub const ZERO_BYTE: &str = "A name or an id cannot contain a zero byte.";
pub struct Connection {
    backend: Backend,
    transaction: Cell<bool>,
    /// A statement of the open transaction failed, so it must not be committed.
    failed: Cell<bool>,
}
enum Backend {
    Sqlite(rusqlite::Connection),
    Postgres(Worker),
}
struct Worker {
    sender: Option<mpsc::Sender<Request>>,
    thread: Option<std::thread::JoinHandle<()>>,
}
impl Drop for Worker {
    fn drop(&mut self) {
        self.sender.take();
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}
struct Request {
    sql: String,
    /// `None`: several statements without values.
    values: Option<Vec<Value>>,
    /// Whether a new session will do. Never inside a transaction: the rest of one must
    /// not run on its own after the session with its beginning was lost.
    any_session: bool,
    reply: mpsc::Sender<Result<Reply>>,
}
struct Reply {
    rows: Vec<Row>,
    changed: usize,
}
pub struct Row {
    pub(crate) values: Vec<Value>,
}
pub trait RowIndex {
    fn index(self) -> usize;
}
impl RowIndex for usize {
    fn index(self) -> usize {
        self
    }
}
impl Row {
    pub fn get<I: RowIndex, T: FromSql>(&self, index: I) -> Result<T> {
        let i = index.index();
        let value = self
            .values
            .get(i)
            .ok_or(rusqlite::Error::InvalidColumnIndex(i))?;
        T::column_result(ValueRef::from(value)).map_err(|e| {
            rusqlite::Error::FromSqlConversionFailure(i, value.data_type(), Box::new(e))
        })
    }
}
pub trait Parameters {
    fn values(self) -> Result<Vec<Value>>;
}
fn owned(v: &dyn ToSql) -> Result<Value> {
    match v.to_sql()? {
        ToSqlOutput::Borrowed(v) => Ok(v.into()),
        ToSqlOutput::Owned(v) => Ok(v),
        _ => Err(rusqlite::Error::InvalidQuery),
    }
}
impl Parameters for &[&dyn ToSql] {
    fn values(self) -> Result<Vec<Value>> {
        self.iter().map(|v| owned(*v)).collect()
    }
}
impl Parameters for [(); 0] {
    fn values(self) -> Result<Vec<Value>> {
        Ok(vec![])
    }
}
impl Parameters for Vec<Value> {
    fn values(self) -> Result<Vec<Value>> {
        Ok(self)
    }
}
macro_rules! parameter_array { ($($n:literal),*) => { $(impl<T: ToSql> Parameters for [T; $n] { fn values(self) -> Result<Vec<Value>> { self.iter().map(|v| owned(v)).collect() } })* }; }
parameter_array!(1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16);

/// How this service opens a PostgreSQL connection: plain text only to this machine, and
/// everywhere else TLS with the server's certificate and name checked, whatever `sslmode`
/// says. `sslrootcert` in the address names a file with the database's own certificate
/// authority. No error repeats the address.
pub(crate) fn postgres_settings(url: &str) -> Result<(tokio_postgres::Config, MakeTlsConnector)> {
    use tokio_postgres::config::{Host, SslMode};
    let invalid = |problem: &str| {
        tracing::error!(problem, "The database cannot be reached");
        rusqlite::Error::InvalidQuery
    };
    let (address, authorities) = without_tls(url);
    let mut config: tokio_postgres::Config = address
        .parse()
        .map_err(|_| invalid("DATABASE_URL is not a PostgreSQL address"))?;
    let mut loopback = true;
    for host in config.get_hosts() {
        let Host::Tcp(host) = host else {
            return Err(invalid("DATABASE_URL must name a host"));
        };
        loopback &= host
            .parse::<std::net::IpAddr>()
            .is_ok_and(|a| a.is_loopback());
    }
    if config.get_hosts().is_empty() {
        return Err(invalid("DATABASE_URL must name a host"));
    }
    config
        .connect_timeout(Duration::from_secs(5))
        .keepalives_idle(Duration::from_secs(15))
        .keepalives_interval(Duration::from_secs(5))
        .tcp_user_timeout(Duration::from_secs(20))
        .ssl_mode(if loopback {
            SslMode::Disable
        } else {
            SslMode::Require
        });
    let mut tls = native_tls::TlsConnector::builder();
    if let Some(file) = authorities {
        let certificates = std::fs::read(file)
            .ok()
            .and_then(|pem| native_tls::Certificate::stack_from_pem(&pem).ok())
            .filter(|certificates| !certificates.is_empty())
            .ok_or_else(|| {
                invalid(
                    "sslrootcert in DATABASE_URL does not name a readable PEM file with certificates",
                )
            })?;
        for certificate in certificates {
            tls.add_root_certificate(certificate);
        }
    }
    let tls = tls.build().map_err(|_| invalid("TLS is not available"))?;
    Ok((config, MakeTlsConnector::new(tls)))
}
/// The address without `sslmode` and `sslrootcert`, which the driver would refuse, and the
/// file that `sslrootcert` names.
fn without_tls(url: &str) -> (String, Option<String>) {
    // The settings begin at the first "?" after the password.
    let host = url.find('@').unwrap_or(0);
    let Some(query) = url[host..].find('?').map(|at| host + at) else {
        return (url.to_owned(), None);
    };
    let mut file = None;
    let mut rest = Vec::new();
    for setting in url[query + 1..].split('&') {
        match setting.split_once('=').map_or(setting, |(name, _)| name) {
            "sslmode" => {}
            "sslrootcert" => {
                let setting = setting.replace('+', "%2B");
                file = url::form_urlencoded::parse(setting.as_bytes())
                    .next()
                    .map(|(_, file)| file.into_owned());
            }
            _ => rest.push(setting),
        }
    }
    let mut address = url[..query].to_owned();
    if !rest.is_empty() {
        address += &format!("?{}", rest.join("&"));
    }
    (address, file)
}
/// Opens one PostgreSQL connection by the rules above.
pub fn postgres_client(url: &str) -> Result<postgres::Client> {
    let (config, tls) = postgres_settings(url)?;
    postgres::Config::from(config)
        .connect(tls)
        .map_err(|e| failure(e, "connect", None).error)
}

/// A session keeps buffers as large as the largest request and answer it ever had. After
/// one of this many bytes it is replaced, so that a few large results do not fill the memory.
const LARGE: usize = 1024 * 1024;
/// One session, with the statements it has prepared.
struct Session {
    client: postgres::Client,
    prepared: HashMap<String, postgres::Statement>,
    large: bool,
}
fn size(values: &[Value]) -> usize {
    let bytes = |value: &Value| match value {
        Value::Text(text) => text.len(),
        Value::Blob(blob) => blob.len(),
        _ => 0,
    };
    values.iter().map(bytes).sum()
}
struct Failure {
    error: rusqlite::Error,
    /// The session is gone, not only the statement.
    lost: bool,
}
impl Session {
    fn open(url: &str) -> Result<Self> {
        let mut client = postgres_client(url)?;
        client
            .batch_execute(SESSION)
            .map_err(|e| failure(e, "connect", None).error)?;
        Ok(Self {
            client,
            prepared: HashMap::new(),
            large: false,
        })
    }
}
/// Answer requests until the pool is dropped. A lost session is replaced by a new one.
fn work(url: &str, requests: mpsc::Receiver<Request>) {
    let mut session: Option<Session> = None;
    for request in requests {
        let Request {
            sql,
            values,
            any_session,
            reply,
        } = request;
        // Reading, or beginning, can simply be done again.
        let mut again = any_session && (sql.starts_with("SELECT") || sql.starts_with("BEGIN"));
        let result = loop {
            if session.as_ref().is_none_or(|s| s.client.is_closed()) {
                session = None;
                if !any_session {
                    break Err(rusqlite::Error::InvalidQuery);
                }
                match Session::open(url) {
                    Ok(new) => session = Some(new),
                    Err(error) => break Err(error),
                }
            }
            let current = session.as_mut().expect("opened above");
            match current.run(&sql, values.as_deref()) {
                Ok(reply) => break Ok(reply),
                Err(failure) => {
                    if failure.lost {
                        session = None;
                        if std::mem::take(&mut again) {
                            continue;
                        }
                    }
                    break Err(failure.error);
                }
            }
        };
        let _ = reply.send(result);
        let open = if any_session {
            sql.starts_with("BEGIN")
        } else {
            !matches!(sql.as_str(), "COMMIT" | "ROLLBACK")
        };
        if !open && session.as_ref().is_some_and(|s| s.large) {
            session = None;
        }
    }
}

impl Connection {
    fn new(backend: Backend) -> Self {
        Self {
            backend,
            transaction: Cell::new(false),
            failed: Cell::new(false),
        }
    }
    pub fn open(path: &Path) -> Result<Self> {
        Ok(Self::new(Backend::Sqlite(rusqlite::Connection::open(
            path,
        )?)))
    }
    /// Connects when it is first used.
    pub fn postgres(url: &str) -> Result<Self> {
        let url = url.to_owned();
        let (sender, receiver) = mpsc::channel::<Request>();
        let thread = std::thread::Builder::new()
            .name("connect-postgres".into())
            .spawn(move || work(&url, receiver))
            .map_err(|_| rusqlite::Error::InvalidQuery)?;
        Ok(Self::new(Backend::Postgres(Worker {
            sender: Some(sender),
            thread: Some(thread),
        })))
    }
    pub fn is_postgres(&self) -> bool {
        matches!(self.backend, Backend::Postgres(_))
    }
    pub fn busy_timeout(&self, timeout: std::time::Duration) -> Result<()> {
        if let Backend::Sqlite(db) = &self.backend {
            db.busy_timeout(timeout)?;
        }
        Ok(())
    }
    fn send(&self, sql: String, values: Option<Vec<Value>>, any_session: bool) -> Result<Reply> {
        let Backend::Postgres(worker) = &self.backend else {
            return Err(rusqlite::Error::InvalidQuery);
        };
        let (reply, result) = mpsc::channel();
        worker
            .sender
            .as_ref()
            .ok_or(rusqlite::Error::InvalidQuery)?
            .send(Request {
                sql,
                values,
                any_session,
                reply,
            })
            .map_err(|_| rusqlite::Error::InvalidQuery)?;
        waiting(|| result.recv()).map_err(|_| rusqlite::Error::InvalidQuery)?
    }
    pub fn execute_batch(&self, sql: &str) -> Result<()> {
        match &self.backend {
            Backend::Sqlite(db) => db.execute_batch(sql),
            Backend::Postgres(_) => {
                let result = self.send(sql.into(), None, !self.transaction.get());
                self.failed.set(self.failed.get() || result.is_err());
                result.map(|_| ())
            }
        }
    }
    fn query(&self, sql: &str, values: Vec<Value>) -> Result<Reply> {
        // PostgreSQL cannot store it in a text, and nothing is ever found by it.
        if values
            .iter()
            .any(|value| matches!(value, Value::Text(text) if text.contains('\0')))
        {
            return Err(rusqlite::Error::InvalidParameterName(ZERO_BYTE.into()));
        }
        match &self.backend {
            Backend::Sqlite(db) => {
                let mut statement = db.prepare(sql)?;
                let width = statement.column_count();
                if width == 0 {
                    return Ok(Reply {
                        rows: vec![],
                        changed: statement.execute(rusqlite::params_from_iter(values))?,
                    });
                }
                let rows = statement
                    .query_map(rusqlite::params_from_iter(values), |r| {
                        Ok(Row {
                            values: (0..width).map(|i| r.get(i)).collect::<Result<_>>()?,
                        })
                    })?
                    .collect::<Result<_>>()?;
                Ok(Reply { rows, changed: 0 })
            }
            Backend::Postgres(_) => {
                let result = self.send(translate(sql), Some(values), !self.transaction.get());
                self.failed.set(self.failed.get() || result.is_err());
                result
            }
        }
    }
    /// Write. Outside a transaction it is one of its own.
    pub fn execute<P: Parameters>(&self, sql: &str, params: P) -> Result<usize> {
        if self.transaction.get() || !self.is_postgres() {
            return self.execute_alone(sql, params);
        }
        let tx = self.begin(WRITE)?;
        let changed = tx.execute_alone(sql, params)?;
        tx.commit()?;
        Ok(changed)
    }
    /// Write with one statement that is right whatever other copies write at the same
    /// time, so it does not wait for them.
    pub fn execute_alone<P: Parameters>(&self, sql: &str, params: P) -> Result<usize> {
        self.query(sql, params.values()?).map(|r| r.changed)
    }
    /// Tell every copy something, when the open transaction commits. SQLite has one copy.
    pub fn notify(&self, topic: &str) -> Result<()> {
        if self.is_postgres() {
            self.query("SELECT pg_notify('connect',?)", [topic].values()?)?;
        }
        Ok(())
    }
    pub fn query_row<P: Parameters, T>(
        &self,
        sql: &str,
        params: P,
        f: impl FnOnce(&Row) -> Result<T>,
    ) -> Result<T> {
        let rows = self.query(sql, params.values()?)?.rows;
        f(rows.first().ok_or(rusqlite::Error::QueryReturnedNoRows)?)
    }
    pub fn prepare<'a>(&'a self, sql: &str) -> Result<Statement<'a>> {
        Ok(Statement {
            db: self,
            sql: sql.into(),
        })
    }
    pub fn transaction(&mut self) -> Result<Transaction<'_>> {
        self.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
    }
    pub fn transaction_with_behavior(
        &mut self,
        behavior: rusqlite::TransactionBehavior,
    ) -> Result<Transaction<'_>> {
        self.begin(if self.is_postgres() {
            WRITE
        } else {
            match behavior {
                rusqlite::TransactionBehavior::Deferred => "BEGIN DEFERRED",
                rusqlite::TransactionBehavior::Exclusive => "BEGIN EXCLUSIVE",
                _ => "BEGIN IMMEDIATE",
            }
        })
    }
    fn begin(&self, sql: &str) -> Result<Transaction<'_>> {
        if self.transaction.get() {
            return Err(rusqlite::Error::InvalidQuery);
        }
        if let Err(error) = self.execute_batch(sql) {
            // It may have begun and only waited too long for its turn.
            let _ = self.send("ROLLBACK".into(), None, false);
            return Err(error);
        }
        self.transaction.set(true);
        self.failed.set(false);
        Ok(Transaction {
            db: self,
            committed: false,
        })
    }
}
pub struct Statement<'a> {
    db: &'a Connection,
    sql: String,
}
impl Statement<'_> {
    pub fn query_map<P: Parameters, T>(
        &mut self,
        params: P,
        mut f: impl FnMut(&Row) -> Result<T>,
    ) -> Result<std::vec::IntoIter<Result<T>>> {
        Ok(self
            .db
            .query(&self.sql, params.values()?)?
            .rows
            .iter()
            .map(&mut f)
            .collect::<Vec<_>>()
            .into_iter())
    }
}
pub struct Transaction<'a> {
    db: &'a Connection,
    committed: bool,
}
impl Deref for Transaction<'_> {
    type Target = Connection;
    fn deref(&self) -> &Connection {
        self.db
    }
}
impl Transaction<'_> {
    pub fn commit(mut self) -> Result<()> {
        // PostgreSQL would answer COMMIT by silently undoing everything.
        if self.db.failed.get() {
            return Err(rusqlite::Error::InvalidQuery);
        }
        self.db.execute_batch("COMMIT")?;
        self.committed = true;
        self.db.transaction.set(false);
        Ok(())
    }
}
impl Drop for Transaction<'_> {
    fn drop(&mut self) {
        if !self.committed {
            let _ = self.db.execute_batch("ROLLBACK");
            self.db.transaction.set(false);
        }
    }
}

fn failure(error: postgres::Error, phase: &str, sql: Option<&str>) -> Failure {
    use sha2::Digest;
    let fingerprint = sql.map(|s| hex::encode(sha2::Sha256::digest(s.as_bytes())));
    let code = error.code().map(|c| c.code());
    // Two requests that want the same name are no failure: the second hears so.
    if code != Some("23505") {
        tracing::error!(
            phase,
            sqlstate = code.unwrap_or("none"),
            connection_closed = error.is_closed(),
            sql_sha256 = fingerprint.as_deref().unwrap_or("none"),
            "PostgreSQL operation failed"
        );
    }
    // PostgreSQL detail may contain a conflicting record or private query value.
    // Do not propagate its text into the application's storage error log.
    Failure {
        error: if code.is_some_and(|c| c.starts_with("23")) {
            rusqlite::Error::SqliteFailure(
                rusqlite::ffi::Error::new(rusqlite::ffi::SQLITE_CONSTRAINT),
                None,
            )
        } else {
            rusqlite::Error::InvalidQuery
        },
        // No code: the connection itself failed. 57P: the database stops or ended it.
        lost: code.is_none_or(|c| c.starts_with("57P")),
    }
}
#[derive(Debug)]
struct PgValue<'a>(&'a Value);
impl postgres::types::ToSql for PgValue<'_> {
    fn to_sql(
        &self,
        ty: &postgres::types::Type,
        out: &mut bytes::BytesMut,
    ) -> std::result::Result<postgres::types::IsNull, Box<dyn std::error::Error + Sync + Send>>
    {
        use postgres::types::{IsNull, Type};
        match self.0 {
            Value::Null => Ok(IsNull::Yes),
            Value::Text(v) => postgres::types::ToSql::to_sql(v, ty, out),
            Value::Blob(v) => postgres::types::ToSql::to_sql(v, ty, out),
            Value::Real(v) => postgres::types::ToSql::to_sql(v, ty, out),
            Value::Integer(v) => match *ty {
                Type::INT4 => postgres::types::ToSql::to_sql(&i32::try_from(*v)?, ty, out),
                Type::INT2 => postgres::types::ToSql::to_sql(&i16::try_from(*v)?, ty, out),
                Type::BOOL => postgres::types::ToSql::to_sql(&(*v != 0), ty, out),
                _ => postgres::types::ToSql::to_sql(v, ty, out),
            },
        }
    }
    fn accepts(_: &postgres::types::Type) -> bool {
        true
    }
    postgres::types::to_sql_checked!();
}
impl Session {
    fn run(&mut self, sql: &str, values: Option<&[Value]>) -> std::result::Result<Reply, Failure> {
        let Some(values) = values else {
            self.client
                .batch_execute(sql)
                .map_err(|e| failure(e, "batch", None))?;
            return Ok(Reply {
                rows: vec![],
                changed: 0,
            });
        };
        if !self.prepared.contains_key(sql) {
            let statement = self
                .client
                .prepare(sql)
                .map_err(|e| failure(e, "prepare", Some(sql)))?;
            self.prepared.insert(sql.into(), statement);
        }
        let statement = &self.prepared[sql];
        self.large |= size(values) > LARGE;
        let values: Vec<_> = values.iter().map(PgValue).collect();
        let params: Vec<&(dyn postgres::types::ToSql + Sync)> =
            values.iter().map(|v| v as _).collect();
        if statement.columns().is_empty() {
            let changed = self
                .client
                .execute(statement, &params)
                .map_err(|e| failure(e, "execute", Some(sql)))? as usize;
            return Ok(Reply {
                rows: vec![],
                changed,
            });
        }
        let rows = self
            .client
            .query(statement, &params)
            .map_err(|e| failure(e, "query", Some(sql)))?
            .iter()
            .map(|row| decode(row).map_err(|e| failure(e, "decode", Some(sql))))
            .collect::<std::result::Result<Vec<_>, _>>()?;
        self.large |= rows.iter().map(|row| size(&row.values)).sum::<usize>() > LARGE;
        Ok(Reply { rows, changed: 0 })
    }
}
fn decode(row: &postgres::Row) -> std::result::Result<Row, postgres::Error> {
    use postgres::types::Type;
    let mut values = Vec::with_capacity(row.len());
    for (i, column) in row.columns().iter().enumerate() {
        macro_rules! read {
            ($t:ty, $map:expr) => {
                row.try_get::<_, Option<$t>>(i)?.map_or(Value::Null, $map)
            };
        }
        values.push(match *column.type_() {
            Type::INT8 => read!(i64, Value::Integer),
            Type::INT4 => read!(i32, |v| Value::Integer(v.into())),
            Type::INT2 => read!(i16, |v| Value::Integer(v.into())),
            Type::BOOL => read!(bool, |v| Value::Integer(i64::from(v))),
            Type::BYTEA => read!(Vec<u8>, Value::Blob),
            Type::FLOAT8 => read!(f64, Value::Real),
            Type::VOID => Value::Null,
            _ => read!(String, Value::Text),
        });
    }
    Ok(Row { values })
}

/// Translate only the store's small SQL dialect, preserving quoted strings and
/// repeated numbered bindings. No user SQL reaches this adapter.
fn translate(sql: &str) -> String {
    let ignore = sql.starts_with("INSERT OR IGNORE INTO ");
    let sql = sql
        .replacen("INSERT OR IGNORE INTO ", "INSERT INTO ", 1)
        .replace(
            "unixepoch()",
            "CAST(EXTRACT(EPOCH FROM clock_timestamp()) AS BIGINT)",
        );
    let mut result = String::new();
    let mut chars = sql.chars().peekable();
    let mut quote = false;
    let mut next = 1;
    while let Some(c) = chars.next() {
        if c == '\'' {
            quote = !quote;
            result.push(c);
        } else if c == '?' && !quote {
            let mut number = String::new();
            while chars.peek().is_some_and(|c| c.is_ascii_digit()) {
                number.push(chars.next().unwrap());
            }
            let index = number.parse::<usize>().unwrap_or(next);
            next = next.max(index + 1);
            result.push_str(&format!("${index}"));
        } else {
            result.push(c);
        }
    }
    if ignore {
        result.push_str(" ON CONFLICT DO NOTHING");
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn bindings_and_quoted_literals_are_preserved() {
        assert_eq!(
            translate("SELECT '?' FROM records WHERE id=?1 OR name=?1 OR kind=?2"),
            "SELECT '?' FROM records WHERE id=$1 OR name=$1 OR kind=$2"
        );
        assert_eq!(
            translate("INSERT OR IGNORE INTO public_ids(id) VALUES(?)"),
            "INSERT INTO public_ids(id) VALUES($1) ON CONFLICT DO NOTHING"
        );
    }
    #[test]
    fn every_other_machine_needs_tls_whatever_the_address_says() {
        use tokio_postgres::config::SslMode;
        const PASSWORD: &str = "p%40ss%2Fw%3Frd%25";
        let address = |rest: &str| format!("postgresql://connect:{PASSWORD}@{rest}");
        // What every pod gets.
        assert_eq!(
            without_tls(&address(
                "db.example:5432/connect?sslmode=verify-full&sslrootcert=/certificates/rds.pem"
            )),
            (
                address("db.example:5432/connect"),
                Some("/certificates/rds.pem".into())
            )
        );
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("authority+1.pem");
        std::fs::write(&file, AUTHORITY).unwrap();
        let file = file.to_str().unwrap();
        for (rest, mode) in [
            (
                format!("db.example/connect?sslmode=verify-full&sslrootcert={file}"),
                SslMode::Require,
            ),
            (
                format!(
                    "db.example/connect?sslrootcert={}&connect_timeout=3",
                    file.replace('/', "%2F")
                ),
                SslMode::Require,
            ),
            (
                "db.example/connect?sslmode=disable".into(),
                SslMode::Require,
            ),
            ("db.example/connect".into(), SslMode::Require),
            (
                "127.0.0.1/connect?sslmode=verify-full".into(),
                SslMode::Disable,
            ),
        ] {
            let (config, _) = postgres_settings(&address(&rest)).unwrap();
            assert_eq!(config.get_ssl_mode(), mode, "{rest}");
            assert_eq!(config.get_password(), Some(b"p@ss/w?rd%".as_slice()));
            assert_eq!(config.get_dbname(), Some("connect"));
        }
        std::fs::write(dir.path().join("empty.pem"), "").unwrap();
        for wrong in ["missing.pem", "empty.pem"] {
            let wrong = dir.path().join(wrong);
            let rest = format!("db.example/connect?sslrootcert={}", wrong.display());
            assert!(postgres_settings(&address(&rest)).is_err());
        }
    }
    /// Made up; its key was thrown away.
    const AUTHORITY: &str = "-----BEGIN CERTIFICATE-----\n\
        MIIBjzCCATWgAwIBAgIUWu4oqfVyQ2HGyGSZyLsjp2T81d8wCgYIKoZIzj0EAwIw\n\
        HDEaMBgGA1UEAwwRTWFkZS11cCBhdXRob3JpdHkwIBcNMjYxMjI2MDE0ODE1WhgP\n\
        MjEyNjEyMDIwMTQ4MTVaMBwxGjAYBgNVBAMMEU1hZGUtdXAgYXV0aG9yaXR5MFkw\n\
        EwYHKoZIzj0CAQYIKoZIzj0DAQcDQgAEeN43c03/D0h+UfleksIIXnVYWa4OSthw\n\
        QSmOhHajfa/Tp6MKOAOtB7i81xPb//EAno24ceAzBchnzqaIGK3M5aNTMFEwHQYD\n\
        VR0OBBYEFIi/62S2L5oAp6JPzCmIsw+QXHZ0MB8GA1UdIwQYMBaAFIi/62S2L5oA\n\
        p6JPzCmIsw+QXHZ0MA8GA1UdEwEB/wQFMAMBAf8wCgYIKoZIzj0EAwIDSAAwRQIg\n\
        dn6Ba0ECerbGGzrwNsum37vTAtjSDxJxRuapHJdofHACIQDjijaMM+WT2ctaz4gY\n\
        B3JWh4muICB3lPT5rTSB8yoIgQ==\n\
        -----END CERTIFICATE-----\n";
}
