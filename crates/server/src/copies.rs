//! What the running copies of this program share besides the tables: locks by name, and
//! short messages that something happened. With SQLite there is one copy, and both work in
//! its memory.
//!
//! One PostgreSQL connection of its own serves both, on a thread of its own, so slow
//! queries never delay it. When it is lost, it is opened again, and until then everybody
//! who waits for a message looks for themselves more often. PostgreSQL gives up the locks
//! of a lost connection. Whoever held one goes on and may briefly not be alone. So a lock
//! only keeps copies from doing the same thing twice; what must never happen twice is
//! also decided by one write: renewing a sign-in, handing out a job, sending a Ting.
use crate::{
    database::{SESSION, postgres_settings},
    error::{Error, Result},
};
use sha2::{Digest, Sha256};
use std::{
    collections::HashMap,
    sync::{
        Arc, Mutex, Weak,
        atomic::{AtomicU64, Ordering},
    },
    time::Duration,
};
use tokio::{
    sync::{Mutex as AsyncMutex, OwnedMutexGuard, broadcast, oneshot, watch},
    time::Instant,
};
use tokio_postgres::{AsyncMessage, Client};
use tokio_util::sync::{CancellationToken, DropGuard};

/// The message that saved answers about accounts' ids are out of date.
pub const IDS: &str = "ids";
/// A lock gives up when the database does not answer for this long.
const UNREACHABLE: Duration = Duration::from_secs(10);

pub struct Copies {
    /// This copy's name. After a restart it is another copy.
    pub id: String,
    local: Mutex<HashMap<String, Weak<AsyncMutex<()>>>>,
    heard: Heard,
    link: Option<Link>,
}
#[derive(Clone)]
struct Heard {
    messages: broadcast::Sender<String>,
    ids: Arc<AtomicU64>,
}
impl Heard {
    fn message(&self, message: &str) {
        if message.is_empty() || message == IDS {
            self.ids.fetch_add(1, Ordering::SeqCst);
        }
        // Nobody may be waiting.
        let _ = self.messages.send(message.to_owned());
    }
}
struct Link {
    client: watch::Receiver<Option<Arc<Client>>>,
    runtime: tokio::runtime::Handle,
    _stop: DropGuard,
}
/// Held until dropped.
pub struct Guard {
    local: Option<OwnedMutexGuard<()>>,
    shared: Option<(Arc<Client>, i64, tokio::runtime::Handle)>,
}
impl Drop for Guard {
    fn drop(&mut self) {
        if let Some((client, key, runtime)) = self.shared.take() {
            let local = self.local.take();
            runtime.spawn(async move {
                let _ = client
                    .simple_query(&format!("SELECT pg_advisory_unlock({key})"))
                    .await;
                drop(local);
            });
        }
    }
}

impl Copies {
    pub fn new(database_url: Option<&str>) -> Result<Self> {
        let heard = Heard {
            messages: broadcast::channel(1024).0,
            ids: Default::default(),
        };
        let link = database_url
            .map(|url| Link::open(url.to_owned(), heard.clone()))
            .transpose()?;
        Ok(Self {
            id: crate::state::id(),
            local: Default::default(),
            heard,
            link,
        })
    }
    /// Wait until nobody else, in any copy, holds the lock `name`, and hold it.
    pub async fn lock(&self, name: &str) -> Result<Guard> {
        // First the tasks of this copy among themselves: only one of them asks PostgreSQL.
        let local = self.local(name).lock_owned().await;
        let Some(link) = &self.link else {
            return Ok(Guard {
                local: Some(local),
                shared: None,
            });
        };
        let (give, taken) = oneshot::channel();
        let digest = Sha256::digest(name.as_bytes());
        let key = i64::from_be_bytes(digest[..8].try_into().expect("8 bytes"));
        // On its own, so that a request that ends while it waits leaves no lock behind.
        link.runtime.spawn(hold(
            link.client.clone(),
            link.runtime.clone(),
            key,
            local,
            give,
        ));
        taken.await.map_err(|_| Error::internal())?
    }
    fn local(&self, name: &str) -> Arc<AsyncMutex<()>> {
        let mut locks = self.local.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(lock) = locks.get(name).and_then(Weak::upgrade) {
            return lock;
        }
        if locks.len() > 1024 {
            locks.retain(|_, lock| lock.strong_count() > 0);
        }
        let lock = Arc::new(AsyncMutex::new(()));
        locks.insert(name.into(), Arc::downgrade(&lock));
        lock
    }
    /// Say something in this copy. `Connection::notify` tells the others.
    pub fn say(&self, message: &str) {
        self.heard.message(message);
    }
    /// Listen from now on. Look at the database after this and before waiting.
    pub fn listen(&self) -> broadcast::Receiver<String> {
        self.heard.messages.subscribe()
    }
    /// Wait for `message`, but not longer than `at_most`. The caller looks at the database
    /// again in any case: a message can get lost.
    pub async fn wait(
        &self,
        from: &mut broadcast::Receiver<String>,
        message: &str,
        at_most: Duration,
    ) {
        let patience = match self.connected() {
            true => Duration::from_secs(5),
            false => Duration::from_millis(500),
        };
        let _ = tokio::time::timeout(patience.min(at_most), async {
            // An empty message or a missed one can be about anything.
            while from
                .recv()
                .await
                .is_ok_and(|heard| heard != message && !heard.is_empty())
            {}
        })
        .await;
    }
    fn connected(&self) -> bool {
        self.link
            .as_ref()
            .is_none_or(|link| link.client.borrow().is_some())
    }
    /// A saved answer about accounts' ids is good while this stays the same. `None`: this
    /// copy would not hear of a change.
    pub fn ids_version(&self) -> Option<u64> {
        self.connected()
            .then(|| self.heard.ids.load(Ordering::SeqCst))
    }
}

async fn hold(
    client: watch::Receiver<Option<Arc<Client>>>,
    runtime: tokio::runtime::Handle,
    key: i64,
    local: OwnedMutexGuard<()>,
    give: oneshot::Sender<Result<Guard>>,
) {
    let mut pause = Duration::from_millis(5);
    let mut answered = Instant::now();
    while !give.is_closed() {
        let current = client.borrow().clone();
        if let Some(client) = current {
            let sql = format!("SELECT pg_try_advisory_lock({key})");
            if let Ok(rows) = client.simple_query(&sql).await {
                answered = Instant::now();
                let locked = rows.iter().any(|row| {
                    matches!(row, tokio_postgres::SimpleQueryMessage::Row(row) if row.get(0) == Some("t"))
                });
                if locked {
                    // If nobody waits any more, this drops the guard and unlocks.
                    let _ = give.send(Ok(Guard {
                        local: Some(local),
                        shared: Some((client, key, runtime)),
                    }));
                    return;
                }
            }
        }
        if answered.elapsed() > UNREACHABLE {
            let _ = give.send(Err(Error::new(
                503,
                "database_unavailable",
                "Silicon Connect's database does not answer.",
                "Try again in a moment.",
            )));
            return;
        }
        tokio::time::sleep(pause + pause.mul_f64(rand::random::<f64>() / 2.0)).await;
        pause = (pause * 3 / 2).min(Duration::from_millis(250));
    }
}

impl Link {
    fn open(url: String, heard: Heard) -> Result<Self> {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .max_blocking_threads(2)
            .build()?;
        let handle = runtime.handle().clone();
        let stop = CancellationToken::new();
        let stopped = stop.clone();
        let (publish, client) = watch::channel(None);
        std::thread::Builder::new()
            .name("connect-copies".into())
            .spawn(move || {
                runtime.block_on(async {
                    let mut pause = Duration::from_millis(200);
                    loop {
                        let since = Instant::now();
                        tokio::select! {
                            _ = stopped.cancelled() => return,
                            _ = stay_connected(&url, &heard, &publish) => {}
                        }
                        let _ = publish.send(None);
                        tracing::warn!("The connection for locks and messages was lost");
                        if since.elapsed() > Duration::from_secs(60) {
                            pause = Duration::from_millis(200);
                        }
                        tokio::time::sleep(pause).await;
                        pause = (pause * 2).min(Duration::from_secs(5));
                    }
                });
            })?;
        Ok(Self {
            client,
            runtime: handle,
            _stop: stop.drop_guard(),
        })
    }
}
/// Returns when the connection is lost. It ends with this, so PostgreSQL notices.
async fn stay_connected(
    url: &str,
    heard: &Heard,
    publish: &watch::Sender<Option<Arc<Client>>>,
) -> Option<()> {
    let (config, tls) = postgres_settings(url).ok()?;
    let (client, mut connection) = config.connect(tls).await.ok()?;
    let client = Arc::new(client);
    let messages = async {
        while let Some(Ok(message)) = std::future::poll_fn(|cx| connection.poll_message(cx)).await {
            if let AsyncMessage::Notification(message) = message {
                heard.message(message.payload());
            }
        }
    };
    let session = async {
        client
            .batch_execute(&format!("{SESSION} LISTEN connect"))
            .await
            .ok()?;
        // What was said before this is lost: everybody looks for themselves once.
        heard.message("");
        let _ = publish.send(Some(client.clone()));
        loop {
            tokio::time::sleep(Duration::from_secs(10)).await;
            tokio::time::timeout(Duration::from_secs(5), client.simple_query("SELECT 1"))
                .await
                .ok()?
                .ok()?;
        }
    };
    tokio::select! {
        _ = messages => None,
        lost = session => lost,
    }
}
