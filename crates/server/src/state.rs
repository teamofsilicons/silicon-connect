use crate::{
    accounts::Accounts,
    copies::{Copies, Guard},
    error::{Error, Result},
    postgres_store,
    store::Store,
};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use sha2::{Digest, Sha256};
use silicon_connect_core::endpoints;
use std::{collections::HashSet, path::PathBuf, sync::Arc, time::Duration};
use tokio_util::{sync::CancellationToken, task::TaskTracker};

pub fn now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs() as i64
}
pub fn secret(prefix: &str) -> String {
    format!(
        "{prefix}{}",
        URL_SAFE_NO_PAD.encode(rand::random::<[u8; 32]>())
    )
}
pub fn hash(value: &str) -> String {
    hex::encode(Sha256::digest(value.as_bytes()))
}
pub fn id() -> String {
    uuid::Uuid::new_v4().to_string()
}

/// Service configuration. `Debug` redacts the secrets it holds (app secret, webhook
/// secret, Postmark token), so logging a configuration never prints them.
#[derive(Clone)]
pub struct Config {
    pub database_url: Option<String>,
    /// How many connections to PostgreSQL this copy opens at most, one of them for locks
    /// and messages.
    pub database_connections: usize,
    pub master_key: Option<[u8; 32]>,
    /// Threads that work on requests. Waiting for the database does not keep one busy.
    pub threads: usize,
    /// How long a copy that has to stop lets running requests finish.
    pub stop: Duration,
    pub bind: String,
    pub app_id: String,
    pub app_secret: String,
    /// Where Silicon Connect calls Silicon Accounts.
    pub accounts_backend_url: String,
    /// The issuer of access tokens. `None`: Silicon Accounts says it itself.
    pub accounts_issuer: Option<String>,
    pub contacts_backend_url: String,
    pub ting_backend_url: String,
    /// Silicon Ting's pages, where somebody manages their Tings.
    pub ting_url: String,
    pub organizations_backend_url: String,
    /// The Silicon Apps store's pages.
    pub apps_url: String,
    /// `whsec_…` secret that signs Silicon Accounts webhook deliveries.
    pub accounts_webhook_secret: Option<String>,
    /// This service's own address. Providers send people back to `/oauth/callback` on it.
    pub public_url: String,
    pub web_url: String,
    pub data_dir: PathBuf,
    pub upstream_origins: HashSet<String>,
    /// Uuids of the accounts that run Silicon Connect: provider keys, services and
    /// public releases.
    pub admins: std::collections::BTreeSet<String>,
    pub postmark_token: Option<String>,
    pub postmark_from: String,
    /// Who bug reports go to, separated by commas.
    pub report_to: String,
}
impl std::fmt::Debug for Config {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let redacted = |set: bool| if set { "<redacted>" } else { "<not set>" };
        f.debug_struct("Config")
            .field("database_url", &redacted(self.database_url.is_some()))
            .field("database_connections", &self.database_connections)
            .field("master_key", &redacted(self.master_key.is_some()))
            .field("threads", &self.threads)
            .field("stop", &self.stop)
            .field("bind", &self.bind)
            .field("app_id", &self.app_id)
            .field("app_secret", &redacted(!self.app_secret.is_empty()))
            .field("accounts_backend_url", &self.accounts_backend_url)
            .field("accounts_issuer", &self.accounts_issuer)
            .field(
                "accounts_webhook_secret",
                &redacted(self.accounts_webhook_secret.is_some()),
            )
            .field("public_url", &self.public_url)
            .field("web_url", &self.web_url)
            .field("data_dir", &self.data_dir)
            .field("upstream_origins", &self.upstream_origins)
            .field("admins", &self.admins)
            .field("postmark_token", &redacted(self.postmark_token.is_some()))
            .field("postmark_from", &self.postmark_from)
            .field("report_to", &self.report_to)
            .finish()
    }
}

/// Accept `https://` anywhere and `http://` only for this machine (local stacks).
pub fn checked_url(name: &str, value: &str, purpose: &str) -> std::result::Result<String, String> {
    let invalid = || {
        format!(
            "{name} must be {purpose} over https (http is allowed only for localhost and loopback addresses), without credentials, a query or a fragment; got `{value}`."
        )
    };
    let url = url::Url::parse(value.trim()).map_err(|_| invalid())?;
    let loopback = url.host_str().is_some_and(|host| {
        let host = host.trim_matches(['[', ']']);
        host.eq_ignore_ascii_case("localhost")
            || host.to_ascii_lowercase().ends_with(".localhost")
            || host
                .parse::<std::net::IpAddr>()
                .is_ok_and(|ip| ip.is_loopback())
    });
    if !(url.scheme() == "https" || url.scheme() == "http" && loopback)
        || url.host_str().is_none()
        || !url.username().is_empty()
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
    {
        return Err(invalid());
    }
    Ok(value.trim().trim_end_matches('/').to_owned())
}

impl Config {
    /// Read and validate the environment. Returns the configuration and warnings
    /// for the operator, or one exact message naming what is wrong.
    pub fn from_env() -> std::result::Result<(Self, Vec<String>), String> {
        Self::read(|name| std::env::var(name).ok())
    }
    fn read(
        setting: impl Fn(&str) -> Option<String>,
    ) -> std::result::Result<(Self, Vec<String>), String> {
        let var = |k: &str| setting(k).filter(|v| !v.trim().is_empty());
        let env = |k: &str, d: &str| var(k).unwrap_or_else(|| d.into());
        let address = |name: &str, default: &str, purpose: &str| {
            checked_url(name, &env(name, default), purpose)
        };
        let master_key = var("CONNECT_MASTER_KEY")
            .map(|raw| {
                hex::decode(raw)
                    .ok()
                    .and_then(|bytes| bytes.try_into().ok())
                    .ok_or_else(|| {
                        "CONNECT_MASTER_KEY must be 64 hexadecimal characters.".to_owned()
                    })
            })
            .transpose()?;
        let database_url = var("DATABASE_URL");
        if database_url.is_some() && master_key.is_none() {
            return Err("CONNECT_MASTER_KEY is required with DATABASE_URL: the key that encrypts the database, 64 hexadecimal characters.".into());
        }
        let number = |name: &str, default: u64, least: u64| match var(name) {
            None => Ok(default),
            Some(value) => value
                .trim()
                .parse()
                .ok()
                .filter(|number| *number >= least)
                .ok_or_else(|| format!("{name} must be a number, at least {least}.")),
        };
        // With SQLite no other copy answers while this one waits for its last requests.
        let stop = if database_url.is_some() { 590 } else { 5 };
        let accounts_backend_url = address(
            "SILICON_ACCOUNTS_BACKEND_URL",
            endpoints::ACCOUNTS_BACKEND,
            "the Silicon Accounts backend",
        )?;
        let accounts_issuer = (accounts_backend_url == endpoints::ACCOUNTS_BACKEND)
            .then(|| endpoints::ACCOUNTS.into());
        let app_id = env("CONNECT_APP_ID", "silicon-connect");
        if app_id.len() > 64
            || !app_id
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
        {
            return Err(format!(
                "CONNECT_APP_ID must be Silicon Connect's Silicon Accounts app id (lowercase letters, digits and hyphens); got `{app_id}`."
            ));
        }
        let app_secret = var("CONNECT_APP_SECRET").ok_or_else(|| {
            format!("CONNECT_APP_SECRET is required: set it to the secret of the `{app_id}` app in Silicon Accounts. Silicon Connect uses it to look up accounts and to check that sign-ins are still active.")
        })?;
        let accounts_webhook_secret = var("CONNECT_ACCOUNTS_WEBHOOK_SECRET");
        if let Some(secret) = &accounts_webhook_secret
            && (!secret.starts_with("whsec_") || secret.len() < 16 || secret.trim() != secret)
        {
            return Err("CONNECT_ACCOUNTS_WEBHOOK_SECRET must be the whsec_… signing secret Silicon Accounts shows for Silicon Connect's webhook.".into());
        }
        let own = |name: &str, default: &str| {
            let value = env(name, default);
            value.trim().trim_end_matches('/').to_owned()
        };
        let public_url = own("SILICON_CONNECT_BACKEND_URL", "http://127.0.0.1:4380");
        let web_url = own("SILICON_CONNECT_URL", "http://127.0.0.1:4381");
        for (name, value) in [
            ("SILICON_CONNECT_BACKEND_URL", &public_url),
            ("SILICON_CONNECT_URL", &web_url),
        ] {
            if url::Url::parse(value)
                .ok()
                .is_none_or(|url| !matches!(url.scheme(), "http" | "https"))
            {
                return Err(format!(
                    "{name} must be an absolute http(s) URL; got `{value}`."
                ));
            }
        }
        let mut warnings = Vec::new();
        if accounts_webhook_secret.is_none() {
            warnings.push("CONNECT_ACCOUNTS_WEBHOOK_SECRET is not set: POST /webhooks/accounts answers 503, so sign-outs, removed access, id changes and custodian changes reach Silicon Connect only through lookups and token expiry.".into());
        }
        Ok((
            Self {
                database_url,
                database_connections: number("CONNECT_DATABASE_CONNECTIONS", 5, 2)? as usize,
                master_key,
                threads: number("CONNECT_THREADS", 2, 1)? as usize,
                stop: Duration::from_secs(number("CONNECT_STOP_SECONDS", stop, 1)?),
                bind: env("CONNECT_BIND", "127.0.0.1:4380"),
                app_id,
                app_secret,
                accounts_backend_url,
                accounts_issuer,
                organizations_backend_url: address(
                    "SILICON_ORGANIZATIONS_BACKEND_URL",
                    endpoints::ORGANIZATIONS_BACKEND,
                    "the Silicon Organizations backend",
                )?,
                contacts_backend_url: address(
                    "SILICON_CONTACTS_BACKEND_URL",
                    endpoints::CONTACTS_BACKEND,
                    "the Silicon Contacts backend",
                )?,
                ting_backend_url: address(
                    "SILICON_TING_BACKEND_URL",
                    endpoints::TING_BACKEND,
                    "the Silicon Ting backend",
                )?,
                ting_url: address(
                    "SILICON_TING_URL",
                    endpoints::TING,
                    "Silicon Ting's website",
                )?,
                apps_url: address(
                    "SILICON_APPS_URL",
                    endpoints::APPS,
                    "the Silicon Apps website",
                )?,
                accounts_webhook_secret,
                public_url,
                web_url,
                data_dir: PathBuf::from(env("CONNECT_DATA_DIR", ".local/server")),
                upstream_origins: env("CONNECT_ALLOWED_UPSTREAM_ORIGINS", "")
                    .split(',')
                    .filter(|s| !s.is_empty())
                    .map(str::to_owned)
                    .collect(),
                admins: env("CONNECT_ADMINS", "")
                    .split(',')
                    .map(|uuid| uuid.trim().to_owned())
                    .filter(|uuid| !uuid.is_empty())
                    .collect(),
                postmark_token: var("POSTMARK_SERVER_TOKEN"),
                postmark_from: env("CONNECT_REPORT_FROM", "connect@teamofsilicons.com"),
                report_to: env("CONNECT_REPORT_TO", "connect@teamofsilicons.com"),
            },
            warnings,
        ))
    }
    /// A local configuration for tests: everything under `data_dir`, Silicon
    /// Accounts at `accounts_url`.
    #[cfg(test)]
    pub fn local(data_dir: impl Into<PathBuf>, accounts_url: &str) -> Self {
        Self {
            database_url: None,
            database_connections: 5,
            master_key: None,
            threads: 2,
            stop: Duration::from_secs(5),
            bind: "127.0.0.1:0".into(),
            app_id: "silicon-connect".into(),
            app_secret: "fixture-app-secret".into(),
            accounts_backend_url: accounts_url.trim_end_matches('/').into(),
            accounts_issuer: Some(accounts_url.trim_end_matches('/').into()),
            organizations_backend_url: accounts_url.into(),
            contacts_backend_url: accounts_url.into(),
            ting_backend_url: accounts_url.into(),
            ting_url: accounts_url.into(),
            apps_url: endpoints::APPS.into(),
            accounts_webhook_secret: None,
            public_url: "http://127.0.0.1:4241".into(),
            web_url: "http://127.0.0.1:4240".into(),
            data_dir: data_dir.into(),
            upstream_origins: HashSet::new(),
            admins: Default::default(),
            postmark_token: None,
            postmark_from: "connect@teamofsilicons.com".into(),
            report_to: "connect@teamofsilicons.com".into(),
        }
    }
}

#[derive(Clone)]
pub struct App {
    pub config: Arc<Config>,
    pub store: Arc<Store>,
    pub accounts: Arc<Accounts>,
    pub http: reqwest::Client,
    pub copies: Arc<Copies>,
    /// Work that must end properly even when nobody waits for it any more: running calls
    /// and renewals of a sign-in. The program stops after them.
    pub tasks: TaskTracker,
    /// Set when this copy has to stop.
    pub stopping: CancellationToken,
}
/// The key on disk, made at the first start. Only without PostgreSQL.
fn key_file(config: &Config) -> Result<[u8; 32]> {
    let path = config.data_dir.join("master.key");
    if path.exists() {
        return std::fs::read(&path)?
            .try_into()
            .map_err(|_| Error::internal());
    }
    let key = rand::random::<[u8; 32]>();
    let mut opts = std::fs::OpenOptions::new();
    opts.create_new(true).write(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    use std::io::Write;
    opts.open(&path)?.write_all(&key)?;
    Ok(key)
}
fn sqlite(config: &Config) -> Result<Store> {
    std::fs::create_dir_all(&config.data_dir)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&config.data_dir, std::fs::Permissions::from_mode(0o700))?;
    }
    let key = match config.master_key {
        Some(key) => key,
        None => key_file(config)?,
    };
    Store::open(&config.data_dir.join("connect.sqlite"), &key)
}
impl App {
    pub fn new(config: Config) -> Result<Self> {
        let store = match &config.database_url {
            None => sqlite(&config)?,
            Some(url) => {
                let key = config.master_key.ok_or_else(Error::internal)?;
                Store::postgres(url, &key, config.database_connections - 1)?
            }
        };
        let store = Arc::new(store);
        let copies = Arc::new(Copies::new(config.database_url.as_deref())?);
        let client = silicon_accounts_client::AccountsClient::builder()
            .base_url(&config.accounts_backend_url)
            .user_agent(format!(
                "silicon-connect-server/{}",
                env!("CARGO_PKG_VERSION")
            ))
            .build()
            .map_err(|error| {
                Error::new(
                    500,
                    "invalid_accounts_configuration",
                    format!(
                        "The Silicon Accounts client could not be configured: {}",
                        error.message()
                    ),
                    "Correct SILICON_ACCOUNTS_BACKEND_URL and restart Silicon Connect.",
                )
            })?;
        let accounts = Accounts::new(
            client,
            &config.app_id,
            &config.app_secret,
            config.accounts_issuer.clone(),
            store.clone(),
            copies.clone(),
        );
        Ok(Self {
            config: Arc::new(config),
            store,
            accounts: Arc::new(accounts),
            copies,
            tasks: TaskTracker::new(),
            stopping: CancellationToken::new(),
            http: reqwest::Client::builder()
                .redirect(reqwest::redirect::Policy::none())
                .timeout(std::time::Duration::from_secs(12))
                .build()
                .map_err(|_| Error::internal())?,
        })
    }
    /// Prepare the PostgreSQL database for this version. `serve` starts only after this.
    pub fn migrate(config: Config) -> Result<()> {
        let app = Self::new(config)?;
        postgres_store::prepare(&app.store)?;
        crate::directory::seed(&app)?;
        if !postgres_store::served(&app.store)? {
            crate::calls::find_pending(&app)?;
        }
        postgres_store::prepared(&app.store)
    }
    /// Wait until nobody else, in any copy, holds the lock `key`, and hold it.
    pub async fn lock(&self, key: &str) -> Result<Guard> {
        self.copies.lock(key).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    #[test]
    fn debug_output_never_contains_the_secrets() {
        let mut config = Config::local("/tmp/silicon-connect-debug", "http://127.0.0.1:9");
        config.app_secret = "sa_app_connect_very_secret_value".into();
        config.accounts_webhook_secret = Some("whsec_also_very_secret_value".into());
        config.postmark_token = Some("postmark-token-secret-value".into());
        let printed = format!("{config:?}");
        for secret in [
            "sa_app_connect_very_secret_value",
            "whsec_also_very_secret_value",
            "postmark-token-secret-value",
        ] {
            assert!(!printed.contains(secret), "{printed}");
        }
        assert!(printed.contains("app_secret: \"<redacted>\""), "{printed}");
        assert!(printed.contains("http://127.0.0.1:9"), "{printed}");
        config.postmark_token = None;
        assert!(format!("{config:?}").contains("postmark_token: \"<not set>\""));
    }

    fn read(settings: &[(&str, &str)]) -> Config {
        let settings = HashMap::from([("CONNECT_APP_SECRET", "x")])
            .into_iter()
            .chain(settings.iter().copied())
            .collect::<HashMap<_, _>>();
        Config::read(|name| settings.get(name).map(|value| (*value).to_owned()))
            .unwrap()
            .0
    }

    #[test]
    fn addresses_have_one_setting_each_and_a_default() {
        let fresh = read(&[]);
        assert_eq!(fresh.accounts_backend_url, endpoints::ACCOUNTS_BACKEND);
        assert_eq!(fresh.accounts_issuer.as_deref(), Some(endpoints::ACCOUNTS));
        assert_eq!(
            fresh.organizations_backend_url,
            endpoints::ORGANIZATIONS_BACKEND
        );
        assert_eq!(fresh.contacts_backend_url, endpoints::CONTACTS_BACKEND);
        assert_eq!(fresh.ting_backend_url, endpoints::TING_BACKEND);
        assert_eq!(fresh.ting_url, endpoints::TING);
        assert_eq!(fresh.public_url, "http://127.0.0.1:4380");

        // Somebody's own Accounts: one setting, and it names its issuer itself.
        let own = read(&[("SILICON_ACCOUNTS_BACKEND_URL", "https://backend.a.example/")]);
        assert_eq!(own.accounts_backend_url, "https://backend.a.example");
        assert_eq!(own.accounts_issuer, None);
        // Earlier names mean nothing any more.
        let earlier = read(&[
            ("ACCOUNTS_URL", "https://old.example"),
            ("CONNECT_PUBLIC_URL", "https://old.example"),
        ]);
        assert_eq!(earlier.accounts_backend_url, fresh.accounts_backend_url);
        assert_eq!(earlier.public_url, fresh.public_url);
        let refused = Config::read(|name| match name {
            "CONNECT_APP_SECRET" => Some("x".into()),
            "SILICON_ACCOUNTS_BACKEND_URL" => Some("http://a.example".into()),
            _ => None,
        });
        assert!(
            refused
                .err()
                .unwrap()
                .starts_with("SILICON_ACCOUNTS_BACKEND_URL must be")
        );
    }

    #[test]
    fn accounts_urls_require_https_except_on_this_machine() {
        for ok in [
            "https://accounts.teamofsilicons.com",
            "https://accounts.teamofsilicons.com/",
            "http://localhost:9590",
            "http://127.0.0.1:9589",
            "http://[::1]:9589",
            "http://accounts.localhost:9590",
        ] {
            assert!(
                checked_url("SILICON_ACCOUNTS_BACKEND_URL", ok, "x").is_ok(),
                "{ok}"
            );
        }
        assert_eq!(
            checked_url("SILICON_ACCOUNTS_BACKEND_URL", "https://a.example/", "x").unwrap(),
            "https://a.example"
        );
        for bad in [
            "http://accounts.teamofsilicons.com",
            "http://10.0.0.5:9590",
            "https://user:pass@accounts.example",
            "https://accounts.example/?x=1",
            "accounts.example",
            "ftp://localhost",
        ] {
            let error = checked_url(
                "SILICON_ACCOUNTS_BACKEND_URL",
                bad,
                "the Silicon Accounts public URL",
            )
            .unwrap_err();
            assert!(
                error
                    .starts_with("SILICON_ACCOUNTS_BACKEND_URL must be the Silicon Accounts public URL over https"),
                "{error}"
            );
        }
    }
}
