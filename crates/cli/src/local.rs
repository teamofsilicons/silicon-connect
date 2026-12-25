//! Host registries in this home: where they live, the daemon that serves them, local
//! provider accounts.
use crate::{
    CliError, Result,
    args::{AccountCommand, DaemonCommand},
    input_object,
    store::{self, Store},
};
use serde_json::{Value, json};
use silicon_connect_client::Connection;
use silicon_connect_client::local::{Registry, Scope};
use std::{
    fs,
    path::{Path, PathBuf},
};

pub fn registry_path(store: &Store, backend: &str, host_id: &str) -> PathBuf {
    // Server-issued host IDs are opaque identifiers, never paths.
    let safe_id = store::context_key(host_id);
    store
        .context_path(backend, "hosts")
        .join(safe_id)
        .join("registry.json")
}

/// The registry of `host_id` in this home, checked to be for this backend and keyed
/// by uuid.
pub fn require_registry(
    store: &Store,
    backend: &str,
    host_id: &str,
    account_uuid: &str,
) -> Result<PathBuf> {
    let path = registry_path(store, backend, host_id);
    if !path.is_file() {
        return Err(CliError::Input(format!(
            "This host's local registry is not in this home ({}). Configure local execution on the host's own machine, in the home that ran silicon-connect host new; the backend cannot authorize a local process remotely.",
            store.home.display()
        )));
    }
    let registry = Registry::load(&path)?;
    scope(backend, account_uuid).validate_host(&registry, host_id)?;
    Ok(path)
}

fn registry_files(store: &Store, backend: &str) -> Result<Vec<PathBuf>> {
    let folder = store.context_path(backend, "hosts");
    if !folder.exists() {
        return Ok(Vec::new());
    }
    let mut result = Vec::new();
    for entry in fs::read_dir(folder)? {
        let entry = entry?;
        if entry.file_type()?.is_dir() {
            let file = entry.path().join("registry.json");
            if file.is_file() {
                result.push(file);
            }
        }
    }
    result.sort();
    Ok(result)
}

pub fn scope(backend: &str, account_uuid: &str) -> Scope {
    Scope {
        backend_url: backend.into(),
        account_uuid: account_uuid.into(),
    }
}
pub fn registry_lock(path: &Path) -> Result<std::fs::File> {
    Ok(silicon_connect_client::local::lock_registry(path)?)
}
pub async fn start(path: &Path) -> Result<Value> {
    Ok(silicon_connect_client::local::start(path, &std::env::current_exe()?).await?)
}
pub async fn stop(path: &Path) -> Result<Value> {
    Ok(silicon_connect_client::local::stop(path).await?)
}
fn status(path: &Path) -> Result<Value> {
    let mut value = silicon_connect_client::local::status(path)?;
    let registry = Registry::load(path)?;
    value["registry_version"] = json!(registry.version);
    Ok(value)
}

pub async fn daemon_command(store: &Store, backend: &str, command: DaemonCommand) -> Result<Value> {
    let paths = registry_files(store, backend)?;
    if paths.is_empty() {
        return Ok(
            json!({"hosts":[],"note":"No hosts are registered in this home for this backend. Run silicon-connect host new <name>."}),
        );
    }
    let mut hosts = Vec::new();
    for path in paths {
        hosts.push(match command {
            DaemonCommand::Start => {
                start(&path).await?;
                status(&path)?
            }
            DaemonCommand::Stop => {
                stop(&path).await?;
                status(&path)?
            }
            DaemonCommand::Status => status(&path)?,
            DaemonCommand::Run { .. } => unreachable!("handled before local context loading"),
        });
    }
    Ok(json!({"hosts":hosts}))
}

/// `account connect|disconnect|show` for a local connection: credentials stay in the
/// host's registry on this machine. `registry_store` is this home, or `--host-home`.
pub fn account(
    registry_store: &Store,
    backend: &str,
    account_uuid: &str,
    connection: &Connection,
    command: AccountCommand,
) -> Result<Value> {
    let host_id = connection.host_id.as_deref().expect("local connection");
    let path = require_registry(registry_store, backend, host_id, account_uuid)?;
    let _registry_lock = registry_lock(&path)?;
    let mut registry = Registry::load(&path)?;
    let scope = scope(backend, account_uuid);
    let output = match command {
        AccountCommand::Connect {
            input,
            token,
            client_id,
            ..
        } => {
            if client_id.is_some() {
                return Err(CliError::Input("Provider OAuth for a local MCP must run with the provider on its host. Use --token or --input @protected-config.json to save an existing provider credential locally.".into()));
            }
            if token && input.is_some() {
                return Err(CliError::Input(
                    "Use either --token or --input, not both.".into(),
                ));
            }
            let input = if token {
                let secret = rpassword::prompt_password(
                    "Provider bearer token (hidden; kept only on this host): ",
                )?;
                json!({"kind":"bearer","secret":secret})
            } else if let Some(input) = input {
                input_object(&input)?
            } else if connection.auth_mode == "shared" {
                json!({"kind":"host","label":"The host's existing application account"})
            } else {
                return Err(CliError::Input("Personal credentials for a local MCP are configured on its host. Use --token or --input @protected-config.json; they are never uploaded.".into()));
            };
            silicon_connect_client::local::connect_account(
                &mut registry,
                connection,
                &scope,
                input,
            )?
        }
        AccountCommand::Disconnect { .. } => {
            silicon_connect_client::local::disconnect_account(&mut registry, connection, &scope)?
        }
        AccountCommand::Show { .. } => {
            return Ok(silicon_connect_client::local::account_status(
                &registry, connection, &scope,
            )?);
        }
    };
    registry.save(&path)?;
    Ok(output)
}
