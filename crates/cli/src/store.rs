//! Persistent CLI context: the home, settings, sign-ins and host registries under
//! `{home}/.silicon-connect/dir`. The public Rust API client does not read or write this state.
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use silicon_connect_client::endpoints;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};

#[derive(Debug, thiserror::Error)]
pub enum StoreError {
    #[error("{0}")]
    Invalid(String),
    #[error("Could not access protected Silicon Connect state: {0}")]
    Io(#[from] io::Error),
    #[error(
        "Silicon Connect state contains invalid JSON: {0}; restore the state file from a trusted backup or log in from a new home"
    )]
    Json(#[from] serde_json::Error),
}

#[derive(Debug, Clone)]
pub struct Store {
    pub original_home: PathBuf,
    pub home: PathBuf,
    pub directory: PathBuf,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Settings {
    pub backend_url: Option<String>,
    /// The Silicon Accounts backend for this home (deployments of your own).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub accounts_backend_url: Option<String>,
    /// Keys this release does not know, kept verbatim for the release that wrote them.
    #[serde(flatten)]
    pub other: serde_json::Map<String, serde_json::Value>,
}

#[derive(Debug, Serialize, Deserialize)]
struct HomeOverride {
    home: PathBuf,
}

impl Store {
    pub fn discover() -> Result<Self, StoreError> {
        let original_home = std::env::var_os("SILICON_HOME")
            .filter(|home| !home.is_empty())
            .map(PathBuf::from)
            .or_else(dirs::home_dir)
            .ok_or_else(|| {
                StoreError::Invalid(
                    "Cannot find a home directory. Set SILICON_HOME to an existing directory."
                        .into(),
                )
            })?;
        Self::at(original_home)
    }

    /// Open the store under an existing home. Only reads (the optional home pointer);
    /// directories are created when something is written.
    pub fn at(original_home: PathBuf) -> Result<Self, StoreError> {
        require_directory(&original_home)?;
        reject_symlink(&original_home.join(".silicon-connect"))?;
        let pointer = original_home.join(".silicon-connect/home.json");
        let home = match read_optional::<HomeOverride>(&pointer)? {
            Some(saved) => {
                require_directory(&saved.home)?;
                saved.home
            }
            None => original_home.clone(),
        };
        let directory = home.join(".silicon-connect/dir");
        reject_symlink(&home.join(".silicon-connect"))?;
        reject_symlink(&directory)?;
        Ok(Self {
            original_home,
            home,
            directory,
        })
    }

    pub fn change_home(&self, location: &Path) -> Result<PathBuf, StoreError> {
        require_directory(location)?;
        let home = fs::canonicalize(location)?;
        write_protected(
            &self.original_home.join(".silicon-connect/home.json"),
            &HomeOverride { home: home.clone() },
        )?;
        Ok(home)
    }

    pub fn settings(&self) -> Result<Settings, StoreError> {
        Ok(read_optional(&self.directory.join("settings.json"))?.unwrap_or_default())
    }

    pub fn save_settings(&self, settings: &Settings) -> Result<(), StoreError> {
        write_protected(&self.directory.join("settings.json"), settings)
    }

    /// The sign-in at one Silicon Accounts for one backend: `accounts/<key>.json`
    /// (+ `.lock`). One account per home, backend and Accounts; several identities on one
    /// machine use separate homes.
    pub fn sign_in_path(&self, backend: &str, accounts: &str) -> PathBuf {
        let key = context_key(&format!("{backend} {accounts}"));
        self.directory.join("accounts").join(format!("{key}.json"))
    }
    /// Create the sign-in directory (and `.silicon-connect/dir`) owner-only before a sign-in
    /// is written. Reading a sign-in never creates anything.
    pub fn prepare_sign_ins(&self) -> Result<(), StoreError> {
        secure_directory(&self.directory.join("accounts"))
    }

    pub fn context_path(&self, backend: &str, suffix: &str) -> PathBuf {
        self.directory
            .join("contexts")
            .join(context_key(endpoints::saved_as(backend)))
            .join(suffix)
    }
}

fn require_directory(path: &Path) -> Result<(), StoreError> {
    if !path.is_dir() {
        return Err(StoreError::Invalid(format!(
            "{} is not a directory. Create the directory first, then run silicon-connect config home <location>.",
            path.display()
        )));
    }
    Ok(())
}

/// The directory key of one backend. It hashes `[backend, null]` exactly as silicon-connect
/// 0.2 did for production contexts, so existing host registries keep their paths.
pub fn context_key(backend: &str) -> String {
    let material = serde_json::to_vec(&(backend.trim_end_matches('/'), None::<&str>))
        .expect("serializable strings");
    format!("{:x}", Sha256::digest(material))
}

pub fn read_optional<T: serde::de::DeserializeOwned>(path: &Path) -> Result<Option<T>, StoreError> {
    reject_symlink(path)?;
    match fs::read(path) {
        Ok(bytes) => Ok(Some(serde_json::from_slice(&bytes)?)),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e.into()),
    }
}

fn reject_symlink(path: &Path) -> Result<(), StoreError> {
    if fs::symlink_metadata(path).is_ok_and(|metadata| metadata.file_type().is_symlink()) {
        return Err(StoreError::Invalid(format!(
            "Refusing symbolic link at {} for protected state. Choose a home with ordinary Silicon Connect state files.",
            path.display()
        )));
    }
    Ok(())
}

pub fn secure_directory(path: &Path) -> Result<(), StoreError> {
    // Only change Silicon Connect-owned directory permissions, never the user's home.
    if path
        .components()
        .any(|part| part.as_os_str() == ".silicon-connect")
        && path
            .file_name()
            .is_some_and(|name| name != ".silicon-connect")
        && let Some(parent) = path.parent()
    {
        secure_directory(parent)?;
    }
    if !path.exists() {
        if let Some(parent) = path.parent()
            && !parent.exists()
        {
            secure_directory(parent)?;
        }
        fs::create_dir(path)?;
    }
    reject_symlink(path)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(path, fs::Permissions::from_mode(0o700))?;
    }
    Ok(())
}

fn protected_open(path: &Path, exclusive: bool) -> Result<File, StoreError> {
    reject_symlink(path)?;
    let mut options = OpenOptions::new();
    options.read(true).write(true);
    if exclusive {
        options.create_new(true);
    } else {
        options.create(true).truncate(false);
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let file = options.open(path)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        file.set_permissions(fs::Permissions::from_mode(0o600))?;
    }
    Ok(file)
}

pub fn write_protected<T: Serialize>(path: &Path, value: &T) -> Result<(), StoreError> {
    let mut body = serde_json::to_vec_pretty(value)?;
    body.push(b'\n');
    write_bytes_protected(path, &body)
}

/// Write `body` to `path` atomically, owner-only, never through a symbolic link.
pub fn write_bytes_protected(path: &Path, body: &[u8]) -> Result<(), StoreError> {
    let parent = path
        .parent()
        .ok_or_else(|| StoreError::Invalid("State path has no parent".into()))?;
    secure_directory(parent)?;
    reject_symlink(path)?;
    let tmp = parent.join(format!(".write-{}", uuid::Uuid::new_v4()));
    let outcome = (|| {
        let mut file = protected_open(&tmp, true)?;
        file.write_all(body)?;
        file.sync_all()?;
        fs::rename(&tmp, path)?;
        #[cfg(unix)]
        {
            File::open(parent)?.sync_all()?;
        }
        Ok(())
    })();
    if outcome.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    outcome
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};
    #[test]
    fn home_switch_does_not_copy_credentials() {
        let original = tempfile::tempdir().unwrap();
        let other = tempfile::tempdir().unwrap();
        let store = Store::at(original.path().into()).unwrap();
        store.prepare_sign_ins().unwrap();
        let path = store.sign_in_path("http://127.0.0.1:4241", "http://127.0.0.1:9590");
        write_protected(&path, &json!({"secret":"token"})).unwrap();
        store.change_home(other.path()).unwrap();
        let switched = Store::at(original.path().into()).unwrap();
        assert_eq!(switched.home, fs::canonicalize(other.path()).unwrap());
        let copied = switched.sign_in_path("http://127.0.0.1:4241", "http://127.0.0.1:9590");
        assert!(!copied.exists());
        assert!(store.change_home(&other.path().join("missing")).is_err());
    }
    #[test]
    fn sign_ins_are_per_backend_and_accounts_and_registry_paths_do_not_move() {
        let home = tempfile::tempdir().unwrap();
        let store = Store::at(home.path().into()).unwrap();
        let mut paths = std::collections::BTreeSet::new();
        for backend in ["https://one.test", "https://two.test"] {
            for accounts in ["https://a.test", "https://b.test"] {
                paths.insert(store.sign_in_path(backend, accounts));
            }
        }
        assert_eq!(paths.len(), 4);
        // The service has a new address; the hosts saved for it stay where they are.
        let before = context_key("https://api.connect.teamofsilicons.com");
        assert!(
            store
                .context_path(endpoints::CONNECT_BACKEND, "hosts")
                .ends_with(format!("{before}/hosts"))
        );
        // silicon-connect 0.2 hashed [backend, test_id]; production contexts used null.
        assert_eq!(
            context_key("https://api.connect.teamofsilicons.com"),
            format!(
                "{:x}",
                Sha256::digest(br#"["https://api.connect.teamofsilicons.com",null]"#)
            )
        );
    }
    #[test]
    fn settings_keep_keys_this_release_does_not_know() {
        let home = tempfile::tempdir().unwrap();
        let store = Store::at(home.path().into()).unwrap();
        fs::create_dir_all(&store.directory).unwrap();
        write_protected(
            &store.directory.join("settings.json"),
            &json!({"theme":"dark","backend_url":"https://api.example"}),
        )
        .unwrap();
        let mut settings = store.settings().unwrap();
        assert_eq!(settings.backend_url.as_deref(), Some("https://api.example"));
        settings.accounts_backend_url = Some("https://accounts.example".into());
        store.save_settings(&settings).unwrap();
        let saved: Value = read_optional(&store.directory.join("settings.json"))
            .unwrap()
            .unwrap();
        assert_eq!(
            saved,
            json!({"theme":"dark","backend_url":"https://api.example","accounts_backend_url":"https://accounts.example"})
        );
    }
    #[test]
    fn opening_a_store_writes_nothing() {
        let home = tempfile::tempdir().unwrap();
        let store = Store::at(home.path().into()).unwrap();
        assert_eq!(store.settings().unwrap().backend_url, None);
        assert!(!home.path().join(".silicon-connect").exists());
        assert!(Store::at(home.path().join("missing")).is_err());
    }
    #[cfg(unix)]
    #[test]
    fn credentials_are_owner_only_and_symlinks_are_rejected() {
        use std::os::unix::fs::{PermissionsExt, symlink};
        let home = tempfile::tempdir().unwrap();
        let path = home.path().join("state/session.json");
        write_protected(&path, &json!({"token":"secret"})).unwrap();
        assert_eq!(
            fs::metadata(&path).unwrap().permissions().mode() & 0o777,
            0o600
        );
        let link = home.path().join("linked.json");
        symlink(&path, &link).unwrap();
        assert!(read_optional::<Value>(&link).is_err());
        assert!(write_protected(&link, &json!({})).is_err());
    }
}
