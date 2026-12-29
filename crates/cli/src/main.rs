mod args;
mod local;
mod signin;
mod store;

use args::*;
use clap::Parser;
use serde::Serialize;
use serde_json::{Value, json};
use silicon_connect_client::accounts::{SILICON_SIGN_IN, SignInError};
use silicon_connect_client::session::{SessionError, StoredSignIn};
use silicon_connect_client::{
    AccessInput, AllowanceInput, ApiError, Client, ConnectionInput, ConnectionUpdate,
    DecisionInput, DirectoryEntry, DirectoryInput, DirectoryUpdate, ReleaseInput, RequestContext,
    RequestInput, ReviewInput, ServiceConnectInput, ServiceRequestInput, ToolPolicyInput,
};
use std::collections::BTreeMap;
use std::io::{self, Read, Write};
use store::Store;

#[derive(Debug, thiserror::Error)]
enum CliError {
    #[error(transparent)]
    Client(#[from] silicon_connect_client::Error),
    #[error(transparent)]
    Store(#[from] store::StoreError),
    #[error(transparent)]
    Daemon(#[from] silicon_connect_client::local::DaemonError),
    #[error(transparent)]
    Local(#[from] silicon_connect_client::local::Error),
    #[error(transparent)]
    SignIn(#[from] SignInError),
    #[error(transparent)]
    Session(#[from] SessionError),
    #[error("Not signed in to Silicon Connect at {backend}.")]
    NotSignedIn { backend: String },
    #[error("{message}")]
    Coded {
        code: String,
        message: String,
        recovery: String,
    },
    #[error("{0}")]
    Input(String),
    #[error("Local I/O failed: {0}")]
    Io(#[from] io::Error),
    #[error("JSON could not be processed: {0}")]
    Json(#[from] serde_json::Error),
}

fn sign_in_recovery() -> String {
    format!("Carbons: silicon-connect login. Silicons: {SILICON_SIGN_IN}")
}

impl CliError {
    fn public(&self) -> ApiError {
        let coded = |code: &str, message: String, recovery: String| ApiError {
            code: code.into(),
            message,
            recovery: Some(recovery),
            outcome_unknown: false,
        };
        match self {
            Self::Client(error) => error.public(),
            Self::SignIn(error) | Self::Session(SessionError::SignIn(error)) => {
                coded(&error.code(), error.message(), error.hint())
            }
            Self::Session(SessionError::NotSignedIn) => coded(
                "not_signed_in",
                "Not signed in to Silicon Connect.".into(),
                sign_in_recovery(),
            ),
            Self::Session(error @ SessionError::Unreadable { .. }) => coded(
                "session_unreadable",
                error.to_string(),
                format!(
                    "Sign in again ({}); the new sign-in replaces the file.",
                    sign_in_recovery()
                ),
            ),
            Self::Session(error @ SessionError::LockTimeout { .. }) => coded(
                "session_busy",
                error.to_string(),
                "Wait for the other silicon-connect command to finish, then retry.".into(),
            ),
            Self::NotSignedIn { backend } => coded(
                "not_signed_in",
                format!("Not signed in to Silicon Connect at {backend}."),
                sign_in_recovery(),
            ),
            Self::Coded {
                code,
                message,
                recovery,
            } => coded(code, message.clone(), recovery.clone()),
            _ => coded(
                "cli_error",
                self.to_string(),
                "Run silicon-connect <command> --help to see what the command needs.".into(),
            ),
        }
    }
}

type Result<T> = std::result::Result<T, CliError>;

fn main() {
    let cli = Cli::parse();
    let machine = cli.json;
    // Discovery and the bundled docs answer before any async runtime starts: no
    // threads, no network, no home needed and nothing written (Silicon Apps runs
    // these in a sandbox that allows none of that).
    match &cli.command {
        Command::Docs { topic } if !machine => {
            println!("{}", topic.content());
            return;
        }
        Command::Docs { topic } => {
            finish(
                Ok(json!({"topic":topic.name(),"content":topic.content()})),
                machine,
            );
        }
        Command::Accounts => {
            finish(Ok(signin::accounts_json(&cli)), machine);
        }
        Command::Login(LoginArgs {
            action: Some(LoginAction::Status { offline }),
            ..
        }) => {
            let (value, signed_in) = signin::status(&cli, *offline);
            let _ = print_value(&value, machine);
            if !signed_in && !machine {
                eprintln!("Not signed in. {}", sign_in_recovery());
                std::process::exit(1);
            }
            return;
        }
        _ => {}
    }
    let runtime = match tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
    {
        Ok(runtime) => runtime,
        Err(error) => finish(Err(CliError::Io(error)), machine),
    };
    let result = runtime.block_on(run(cli));
    finish(result, machine);
}

fn finish(result: Result<Value>, machine: bool) -> ! {
    match result {
        Ok(value) => {
            let failed = value
                .pointer("/result/isError")
                .and_then(Value::as_bool)
                .unwrap_or(false)
                || value.get("status").and_then(Value::as_str) == Some("delivery_failed");
            if let Err(error) = print_value(&value, machine)
                && !matches!(&error, CliError::Io(e) if e.kind() == io::ErrorKind::BrokenPipe)
            {
                eprintln!("{error}");
                std::process::exit(1);
            }
            std::process::exit(if failed { 1 } else { 0 });
        }
        Err(error) => {
            let public = error.public();
            if machine {
                // stdout stays valid machine-readable output even on failure.
                let _ = print_value(&json!({"error":public}), true);
            } else {
                eprintln!("Error [{}]: {}", public.code, public.message);
                if let Some(recovery) = public.recovery {
                    eprintln!("Recovery: {recovery}");
                }
                if public.outcome_unknown {
                    eprintln!(
                        "Outcome unknown: do not repeat a mutating action until its outcome is checked."
                    );
                }
            }
            std::process::exit(1);
        }
    }
}

fn print_value(value: &Value, compact: bool) -> Result<()> {
    let output = if let (Value::String(text), false) = (value, compact) {
        text.clone()
    } else if compact {
        serde_json::to_string(value)?
    } else {
        serde_json::to_string_pretty(value)?
    };
    let stdout = io::stdout();
    let mut handle = stdout.lock();
    writeln!(handle, "{output}")?;
    Ok(())
}

fn tool_matches(tool: &Value, text: &str) -> bool {
    let text = text.to_lowercase();
    ["name", "title", "description"].iter().any(|field| {
        let field = tool.get(field).and_then(Value::as_str);
        field.is_some_and(|field| field.to_lowercase().contains(&text))
    })
}
/// One line for each tool: its name, and the first sentence about it. Tools the caller cannot
/// use are only counted, unless it wants `all`.
fn tool_lines(tools: &[Value], all: bool) -> String {
    let text = |tool: &Value, field| {
        let text = tool.get(field).and_then(Value::as_str).unwrap_or_default();
        // A provider wrote it: nothing in it may control the terminal.
        text.trim()
            .replace(|c: char| c.is_control() && c != '\n', " ")
    };
    let is = |tool: &Value, field| tool.get(field) != Some(&Value::Bool(false));
    let mut lines = Vec::new();
    let mut hidden = 0;
    for tool in tools {
        let why = match (is(tool, "approved"), is(tool, "enabled")) {
            (false, _) => " (not approved for you)",
            (_, false) => " (switched off)",
            _ => "",
        };
        if !why.is_empty() && !all {
            hidden += 1;
            continue;
        }
        let about = text(tool, "description");
        let line = about.lines().next().unwrap_or_default();
        let end = line.find(". ").map_or(line.len(), |dot| dot + 1);
        let mut about: String = line[..end].chars().take(160).collect();
        if about.len() < end {
            about.push('…');
        }
        let name = text(tool, "name").replace('\n', " ");
        lines.push(match about.is_empty() {
            true => format!("{name}{why}"),
            false => format!("{name}{why}: {about}"),
        });
    }
    if lines.is_empty() {
        lines.push("No tool you can use was found.".into());
    }
    if hidden > 0 {
        lines.push(format!("{hidden} more that you cannot use: --all"));
    }
    lines.join("\n")
}

fn value<T: Serialize>(item: T) -> Result<Value> {
    Ok(serde_json::to_value(item)?)
}

fn request_context(session: &StoredSignIn) -> RequestContext {
    RequestContext {
        access_token: Some(session.access_token.expose().to_owned()),
        isi: std::env::var("ISI").ok().filter(|v| !v.is_empty()),
    }
}

async fn run(cli: Cli) -> Result<Value> {
    let machine = cli.json;
    if let Command::Daemon(DaemonCommand::Run { registry }) = &cli.command {
        let cancellation = tokio_util::sync::CancellationToken::new();
        let signal = cancellation.clone();
        tokio::spawn(async move {
            if tokio::signal::ctrl_c().await.is_ok() {
                signal.cancel();
            }
        });
        silicon_connect_client::local::run(registry, cancellation).await?;
        return Ok(json!({"stopped":true}));
    }
    match &cli.command {
        Command::Login(args) => return signin::login(&cli, args.clone()).await,
        Command::Logout => return signin::logout(&cli).await,
        _ => {}
    }
    let store = Store::discover()?;
    let mut settings = store.settings()?;
    if let Command::Config(ConfigCommand::Home { location }) = &cli.command {
        let home = store.change_home(location)?;
        return Ok(
            json!({"home":home,"directory":home.join(".silicon-connect/dir"),"credentials_copied":false}),
        );
    }
    let target = signin::Target::resolve(&cli, &settings);
    let client = Client::new(&target.backend)?;
    let backend = client.backend_url();
    match cli.command {
        Command::Config(ConfigCommand::Show) => {
            let signed_in = signin::stored(&store, &target)
                .map(|s| json!({"uuid":s.account.uuid,"id":s.account.id,"kind":s.account.kind}));
            Ok(
                json!({"home":store.home,"directory":store.directory,"backend_url":backend,"accounts_url":target.accounts_pages(),"accounts_backend_url":target.accounts_url,"app_id":target.app_id,"signed_in":signed_in}),
            )
        }
        Command::Config(ConfigCommand::Set {
            key,
            value: setting,
        }) => match key.as_str() {
            "connect-backend-url" => {
                let validated = Client::new(&setting)?;
                settings.backend_url = Some(validated.backend_url());
                store.save_settings(&settings)?;
                Ok(
                    json!({"backend_url":settings.backend_url,"note":"Sign-ins are kept per backend: sign in again for this one if needed."}),
                )
            }
            "accounts-backend-url" => {
                let validated =
                    silicon_connect_client::accounts::SignIn::new(&setting, &target.app_id)?;
                settings.accounts_backend_url = Some(validated.accounts_url());
                store.save_settings(&settings)?;
                Ok(
                    json!({"accounts_backend_url":settings.accounts_backend_url,"note":"Sign-ins are kept per Silicon Accounts: sign in again for this one if needed."}),
                )
            }
            _ => Err(CliError::Input(format!(
                "Unknown setting {key}. Supported settings: connect-backend-url, accounts-backend-url. Use silicon-connect config home <location> to change the storage home."
            ))),
        },
        Command::Daemon(command) => local::daemon_command(&store, &backend, command).await,
        command => {
            let session = signin::signed_in(&store, &target, false).await?;
            let context = request_context(&session);
            let first = dispatch(
                &client,
                &context,
                &store,
                &session,
                command.clone(),
                machine,
            )
            .await;
            match first {
                // The service refused the token itself (expired early by clock skew, or a
                // sign-out it learned about): refresh once and run the command again. If
                // the sign-in really ended, the refresh says so and forgets it. A 401
                // means nothing was executed, so repeating is safe.
                Err(CliError::Client(error))
                    if error.status() == Some(401)
                        && signin::RETRY_CODES.iter().any(|code| error.is_code(code)) =>
                {
                    let session = signin::signed_in(&store, &target, true).await?;
                    let context = request_context(&session);
                    dispatch(&client, &context, &store, &session, command, machine).await
                }
                other => other,
            }
        }
    }
}

#[derive(Default)]
struct ConnectionDraft {
    name: String,
    description: Option<String>,
    transport: Option<Transport>,
    endpoint: Option<String>,
    host: Option<String>,
    command: Option<String>,
    arguments: Vec<String>,
    clear_args: bool,
    auth: Option<AuthMode>,
    owner: Option<String>,
    visibility: Option<String>,
}

impl ConnectionDraft {
    fn resolve(self, entry: Option<&DirectoryEntry>) -> Result<ConnectionInput> {
        let template = entry.and_then(|entry| entry.template.as_ref());
        let transport = self
            .transport
            .map(Transport::value)
            .or_else(|| template.map(|template| template.transport.as_str()))
            .ok_or_else(|| CliError::Input("This directory entry has no connection template. Supply --transport and an endpoint or local process configuration.".into()))?;
        if !matches!(transport, "http" | "stdio") {
            return Err(CliError::Input("Directory template has an unsupported transport. Choose --transport http or stdio explicitly.".into()));
        }
        let auth = self
            .auth
            .map(AuthMode::value)
            .or_else(|| template.map(|template| template.auth_mode.as_str()))
            .unwrap_or("none");
        if !matches!(auth, "none" | "per-user" | "shared") {
            return Err(CliError::Input("Directory template has an unsupported account mode. Choose --auth none, per-user or shared explicitly.".into()));
        }
        let endpoint = self.endpoint.or_else(|| {
            template
                .filter(|template| template.transport == transport && transport == "http")
                .and_then(|template| template.url.clone())
        });
        let arguments = if self.clear_args {
            vec![]
        } else if !self.arguments.is_empty() {
            self.arguments
        } else {
            template
                .filter(|template| template.transport == transport && transport == "stdio")
                .map(|template| template.args.clone())
                .unwrap_or_default()
        };
        if transport == "http" {
            if endpoint.as_deref().is_none_or(|url| url.trim().is_empty()) {
                return Err(CliError::Input("HTTP connections require --url <mcp-url>. Use --host <host> for local-only endpoints.".into()));
            }
            if self.command.is_some() || !arguments.is_empty() {
                return Err(CliError::Input(
                    "--command and --arg apply only to stdio connections.".into(),
                ));
            }
        } else {
            if self.host.is_none() || self.command.is_none() {
                return Err(CliError::Input("stdio connections require --host <registered-host> and an explicit --command <absolute-executable-path>, including when using a directory template. First run silicon-connect host new <name> on that machine.".into()));
            }
            if endpoint.is_some() {
                return Err(CliError::Input(
                    "--url applies only to HTTP connections.".into(),
                ));
            }
            if self
                .command
                .as_ref()
                .is_some_and(|command| !std::path::Path::new(command).is_absolute())
            {
                return Err(CliError::Input("--command must be an absolute executable path; Silicon Connect never runs it through a shell.".into()));
            }
        }
        Ok(ConnectionInput {
            name: self.name,
            description: self.description.unwrap_or_else(|| {
                entry
                    .map(|entry| entry.description.clone())
                    .unwrap_or_default()
            }),
            transport: transport.into(),
            url: endpoint,
            host_id: self.host,
            command: self.command,
            args: arguments,
            auth_mode: auth.into(),
            visibility: self.visibility.unwrap_or_else(|| "invited".into()),
            owner: self.owner,
        })
    }
}

/// Answer the named tools of a request, or every tool that still waits.
async fn decide(
    client: &Client,
    ctx: &RequestContext,
    id: &str,
    tools: Vec<String>,
    approve: bool,
    mut input: DecisionInput,
) -> Result<Value> {
    let asked = client.permission_request(ctx, id).await?.tools;
    input.decisions = if tools.is_empty() {
        asked
            .into_iter()
            .filter(|asked| asked.status == "pending")
            .map(|asked| (asked.tool, approve))
            .collect()
    } else {
        // `read` also names the permission `group:read`.
        tools
            .into_iter()
            .map(|tool| {
                let group = format!("group:{tool}");
                let is_group = asked.iter().any(|asked| asked.tool == group);
                (if is_group { group } else { tool }, approve)
            })
            .collect()
    };
    value(client.decide_request(ctx, id, &input).await?)
}

async fn dispatch(
    client: &Client,
    ctx: &RequestContext,
    store: &Store,
    session: &StoredSignIn,
    command: Command,
    machine: bool,
) -> Result<Value> {
    let backend = client.backend_url();
    let me = session.account.uuid.as_str();
    match command {
        Command::Directory(command) => match command {
            DirectoryCommand::Ls { search } => {
                value(client.directory(ctx, search.as_deref()).await?)
            }
            DirectoryCommand::Show { entry } => value(client.directory_entry(ctx, &entry).await?),
            DirectoryCommand::New { input } => {
                let input: DirectoryInput = serde_json::from_value(input_object(&input)?)?;
                value(client.create_directory_entry(ctx, &input).await?)
            }
            DirectoryCommand::Set { entry, input } => {
                let input: DirectoryInput = serde_json::from_value(input_object(&input)?)?;
                let current = client.directory_entry(ctx, &entry).await?;
                value(
                    client
                        .update_directory_entry(
                            ctx,
                            &current.id,
                            &DirectoryUpdate {
                                input,
                                version: current.version,
                            },
                        )
                        .await?,
                )
            }
            DirectoryCommand::Rm { entry } => {
                Ok(client.delete_directory_entry(ctx, &entry).await?)
            }
            DirectoryCommand::Share { entry, account } => {
                value(client.share_directory_entry(ctx, &entry, &account).await?)
            }
            DirectoryCommand::Unshare { entry, account } => {
                Ok(client.unshare_directory_entry(ctx, &entry, &account).await?)
            }
            DirectoryCommand::Release { entry, message } => value(
                client
                    .request_release(ctx, &entry, &ReleaseInput { message })
                    .await?,
            ),
            DirectoryCommand::Withdraw { entry } => Ok(client.withdraw_release(ctx, &entry).await?),
            DirectoryCommand::Reviews => value(client.reviews(ctx).await?),
            DirectoryCommand::Review {
                entry,
                approve,
                note,
                ..
            } => {
                let submitted = client
                    .reviews(ctx)
                    .await?
                    .into_iter()
                    .find(|waiting| waiting.id == entry)
                    .ok_or_else(|| {
                        CliError::Input("This entry is not waiting for review.".into())
                    })?;
                let version = submitted.version;
                let input = ReviewInput {
                    approve,
                    version,
                    note,
                };
                value(client.review(ctx, &entry, &input).await?)
            }
            DirectoryCommand::Access { entry } => {
                value(client.directory_access(ctx, &entry).await?)
            }
        },
        Command::Connection(command) => match command {
            ConnectionCommand::Register {
                connection,
                environment,
            } => {
                let connection = client.connection(ctx, &connection).await?;
                if connection.owner.uuid != me {
                    return Err(CliError::Input(
                        "Only the connection's owner can approve local execution.".into(),
                    ));
                }
                let host_id = connection.host_id.as_deref().ok_or_else(|| CliError::Input("This is a cloud connection. Only connections assigned to a local host need registration.".into()))?;
                let host = client.host(ctx, host_id).await?;
                if host.owner.uuid != me {
                    return Err(CliError::Input(
                        "The connection's host is not registered by this account.".into(),
                    ));
                }
                let path = local::require_registry(store, &backend, host_id, me)?;
                let _registry_lock = local::registry_lock(&path)?;
                let mut registry = silicon_connect_client::local::Registry::load(&path)?;
                let added = silicon_connect_client::local::register_connection(
                    &mut registry,
                    &connection,
                    &local::scope(&backend, me),
                    parse_environment(environment)?,
                )?;
                if !added {
                    return Ok(
                        json!({"registered":true,"already_registered":true,"connection_id":connection.id,"host_id":host_id,"note":"Existing local credentials and process configuration were preserved."}),
                    );
                }
                registry.save(&path)?;
                Ok(
                    json!({"registered":true,"connection_id":connection.id,"host_id":host_id,"connection":connection}),
                )
            }
            ConnectionCommand::Ls => value(client.connections(ctx).await?),
            ConnectionCommand::Show { connection } => {
                value(client.connection(ctx, &connection).await?)
            }
            ConnectionCommand::New {
                name,
                description,
                from,
                transport,
                endpoint,
                host,
                command,
                arguments,
                clear_args,
                environment,
                auth,
                owner,
                visibility,
                dry_run,
            } => {
                let entry = match from {
                    Some(id) => Some(client.directory_entry(ctx, &id).await?),
                    None => None,
                };
                let draft = ConnectionDraft {
                    name,
                    description,
                    transport,
                    endpoint,
                    host,
                    command,
                    arguments,
                    clear_args,
                    auth,
                    owner,
                    visibility,
                };
                let mut input = draft.resolve(entry.as_ref())?;
                if input.transport != "stdio" && !environment.is_empty() {
                    return Err(CliError::Input(
                        "--env applies only to stdio connections.".into(),
                    ));
                }
                let env = parse_environment(environment)?;
                if dry_run {
                    return Ok(
                        json!({"dry_run":true,"connection":input,"directory":entry.as_ref().map(|entry|json!({"id":entry.id,"name":entry.name,"source":entry.source,"source_url":entry.source_url,"source_revision":entry.source_revision})),"local_environment_keys":env.keys().collect::<Vec<_>>() }),
                    );
                }
                let host_record = match &input.host_id {
                    Some(id) => Some(client.host(ctx, id).await?),
                    None => None,
                };
                let local_path = match &host_record {
                    Some(host) => Some(local::require_registry(store, &backend, &host.id, me)?),
                    None => None,
                };
                input.host_id = host_record.map(|h| h.id);
                let created = client.create_connection(ctx, &input).await?;
                if let Some(path) = local_path {
                    let _registry_lock = local::registry_lock(&path)?;
                    let mut registry = silicon_connect_client::local::Registry::load(&path)?;
                    silicon_connect_client::local::register_connection(
                        &mut registry,
                        &created,
                        &local::scope(&backend, me),
                        env,
                    )?;
                    if let Err(error) = registry.save(&path) {
                        return Err(CliError::Input(format!(
                            "Connection {} was saved, but its local registration failed: {error}. It cannot run. Delete it with silicon-connect connection rm {} and retry after fixing local storage.",
                            created.id, created.id
                        )));
                    }
                }
                value(created)
            }
            ConnectionCommand::Set {
                connection,
                name,
                description,
                visibility,
            } => {
                if name.is_none() && description.is_none() && visibility.is_none() {
                    return Err(CliError::Input(
                        "Choose at least one setting: --name, --description or --visibility."
                            .into(),
                    ));
                }
                let existing = client.connection(ctx, &connection).await?;
                value(
                    client
                        .update_connection(
                            ctx,
                            &existing.id,
                            &ConnectionUpdate {
                                name,
                                description,
                                visibility,
                                version: Some(existing.version),
                            },
                        )
                        .await?,
                )
            }
            ConnectionCommand::Rm { connection } => {
                let existing = client.connection(ctx, &connection).await?;
                let response = client.delete_connection(ctx, &existing.id).await?;
                if let Some(host_id) = &existing.host_id {
                    let path = local::registry_path(store, &backend, host_id);
                    if path.exists() {
                        let _registry_lock = local::registry_lock(&path)?;
                        let mut registry = silicon_connect_client::local::Registry::load(&path)?;
                        silicon_connect_client::local::unregister_connection(
                            &mut registry,
                            &existing,
                            &local::scope(&backend, me),
                        )?;
                        registry.save(&path)?;
                    }
                }
                Ok(response)
            }
        },
        Command::Tool(command) => match command {
            ToolCommand::Ls {
                connection,
                search,
                all,
                mut cursor,
            } => {
                let mut found = Vec::new();
                let mut visited = std::collections::BTreeSet::new();
                loop {
                    let mut page = client.tools(ctx, &connection, cursor.as_deref()).await?;
                    if let Some(tools) = page.result.get_mut("tools").and_then(Value::as_array_mut)
                    {
                        if let Some(text) = &search {
                            tools.retain(|tool| tool_matches(tool, text));
                        }
                        if !machine {
                            found.append(tools);
                        }
                    }
                    if machine {
                        return value(page);
                    }
                    match page.result.get("nextCursor").and_then(Value::as_str) {
                        Some(next) if visited.insert(next.to_owned()) => cursor = Some(next.into()),
                        _ => break,
                    }
                }
                Ok(Value::String(tool_lines(&found, all)))
            }
            ToolCommand::Show { connection, tool } => {
                Ok(client.tool(ctx, &connection, &tool).await?)
            }
            ToolCommand::Call {
                connection,
                tool,
                input,
                idempotency_key,
                timeout_ms,
            } => {
                let arguments = input_object(&input)?;
                let request = silicon_connect_client::RpcInput {
                    method: "tools/call".into(),
                    params: json!({"name":tool,"arguments":arguments}),
                    idempotency_key,
                    timeout_ms,
                };
                let future = client.rpc(ctx, &connection, &request);
                tokio::select! {
                    output = future => value(output?),
                    _ = tokio::signal::ctrl_c() => Err(CliError::Client(silicon_connect_client::Error::Transport { message: "Stopped waiting for the call. The service may still be running it; inspect silicon-connect activity ls and use silicon-connect activity cancel <id>.".into(), outcome_unknown: true })),
                }
            }
            ToolCommand::Set {
                connection,
                tool,
                enabled,
                account,
            } => value(
                client
                    .set_tool_policy(
                        ctx,
                        &connection,
                        &ToolPolicyInput {
                            tool,
                            account,
                            enabled,
                        },
                    )
                    .await?,
            ),
        },
        Command::Account(command) => {
            let (connection_name, account, host_home) = match &command {
                AccountCommand::Connect {
                    connection,
                    host_home,
                    ..
                } => (connection, None, host_home),
                AccountCommand::Disconnect {
                    connection,
                    account,
                    host_home,
                }
                | AccountCommand::Show {
                    connection,
                    account,
                    host_home,
                } => (connection, account.as_deref(), host_home),
            };
            let connection = client.connection(ctx, connection_name).await?;
            if let Some(account) = account {
                // A custodian asking about a Silicon it looks after: the service decides.
                return match (&command, connection.host_id.is_some()) {
                    (AccountCommand::Show { .. }, _) => {
                        value(client.account_for(ctx, &connection.id, account).await?)
                    }
                    (_, true) => Err(CliError::Input("A local provider account lives in its host's registry on that machine; only the account itself can disconnect it there (silicon-connect account disconnect, signed in as that account).".into())),
                    _ => Ok(client
                        .disconnect_account_for(ctx, &connection.id, account)
                        .await?),
                };
            }
            if let Some(host_id) = &connection.host_id {
                let registry_store = match host_home {
                    Some(home) => Store::at(home.clone())?,
                    None => store.clone(),
                };
                if matches!(command, AccountCommand::Show { .. })
                    && !local::registry_path(&registry_store, &backend, host_id).is_file()
                {
                    return value(client.account(ctx, &connection.id).await?);
                }
                return local::account(&registry_store, &backend, me, &connection, command);
            }
            match command {
                AccountCommand::Show { .. } => value(client.account(ctx, &connection.id).await?),
                AccountCommand::Disconnect { .. } => {
                    Ok(client.disconnect_account(ctx, &connection.id).await?)
                }
                AccountCommand::Connect {
                    input,
                    token,
                    client_id,
                    client_secret,
                    ..
                } => {
                    if token && input.is_some() {
                        return Err(CliError::Input(
                            "Use either --token or --input, not both.".into(),
                        ));
                    }
                    if token {
                        let secret =
                            rpassword::prompt_password("Provider bearer token (hidden): ")?;
                        if secret.trim().is_empty() {
                            return Err(CliError::Input(
                                "Provider token must not be empty.".into(),
                            ));
                        }
                        value(
                            client
                                .connect_account(
                                    ctx,
                                    &connection.id,
                                    &json!({"kind":"bearer","secret":secret}),
                                )
                                .await?,
                        )
                    } else if let Some(input) = input {
                        value(
                            client
                                .connect_account(ctx, &connection.id, &input_object(&input)?)
                                .await?,
                        )
                    } else {
                        let secret = client_secret
                            .then(|| rpassword::prompt_password("OAuth client secret (hidden): "))
                            .transpose()?;
                        let mut flow = client
                            .authorize_account(
                                ctx,
                                &connection.id,
                                client_id.as_deref(),
                                secret.as_deref(),
                            )
                            .await?;
                        if let Some(map) = flow.as_object_mut() {
                            map.insert("next_step".into(), json!("Open authorization_url to authorize the provider. After consent, run silicon-connect account show <connection> to check the linked account."));
                        }
                        Ok(flow)
                    }
                }
            }
        }
        Command::Access(command) => match command {
            AccessCommand::New {
                connection,
                account,
                tools,
                role,
            } => value(
                client
                    .grant_access(
                        ctx,
                        &connection,
                        &AccessInput {
                            account,
                            role: Some(role),
                            tools: (!tools.is_empty()).then_some(tools),
                        },
                    )
                    .await?,
            ),
            AccessCommand::Ls {
                connection: Some(connection),
            } => value(client.access(ctx, &connection).await?),
            AccessCommand::Ls { connection: None } => value(client.access_overview(ctx).await?),
            AccessCommand::Rm {
                connection,
                account,
            } => Ok(client.revoke_access(ctx, &connection, &account).await?),
        },
        Command::Service(command) => match command {
            ServiceCommand::Ls { search } => {
                let word = search.unwrap_or_default().to_lowercase();
                let mut services = client.services(ctx).await?;
                services.retain(|s| {
                    format!("{} {} {}", s.name, s.description, s.category)
                        .to_lowercase()
                        .contains(&word)
                });
                value(services)
            }
            ServiceCommand::Show { service } => value(client.service(ctx, &service).await?),
            ServiceCommand::Check { service, from } => value(
                client
                    .service_status(ctx, &service, from.as_deref())
                    .await?,
            ),
            ServiceCommand::Connect {
                service,
                another,
                client_id,
                address,
            } => {
                let client_secret = client_id
                    .is_some()
                    .then(|| {
                        rpassword::prompt_password("OAuth client secret (hidden, empty for none): ")
                    })
                    .transpose()?
                    .filter(|secret| !secret.is_empty());
                let input = ServiceConnectInput {
                    another,
                    url: address,
                    client_id,
                    client_secret,
                    ..Default::default()
                };
                value(client.connect_service(ctx, &service, &input).await?)
            }
            ServiceCommand::Request { service, note } => {
                let listed = client
                    .services(ctx)
                    .await?
                    .iter()
                    .any(|s| s.slug == service);
                let (service, name) = if listed {
                    (Some(service), None)
                } else {
                    (None, Some(service))
                };
                let input = ServiceRequestInput {
                    service,
                    name,
                    note,
                };
                value(client.request_service(ctx, &input).await?)
            }
            ServiceCommand::Cancel { service } => {
                Ok(client.cancel_service_request(ctx, &service).await?)
            }
        },
        Command::Request(command) => match command {
            RequestCommand::Available => value(client.requestable(ctx).await?),
            RequestCommand::New {
                target,
                from,
                permissions,
                tools,
                reason,
            } => {
                let input = if tools.is_empty() {
                    RequestInput {
                        service: Some(target),
                        from,
                        permissions,
                        reason,
                        ..Default::default()
                    }
                } else {
                    RequestInput {
                        connection: target,
                        tools,
                        reason,
                        ..Default::default()
                    }
                };
                value(client.request_permission(ctx, &input).await?)
            }
            RequestCommand::Ls => value(client.requests(ctx).await?),
            RequestCommand::Show { id } => value(client.permission_request(ctx, &id).await?),
            RequestCommand::Approve {
                id,
                tools,
                connection,
                note,
            } => {
                let input = DecisionInput {
                    connection,
                    note,
                    ..Default::default()
                };
                decide(client, ctx, &id, tools, true, input).await
            }
            RequestCommand::Reject {
                id,
                tools,
                block,
                note,
            } => {
                let input = DecisionInput {
                    block,
                    note,
                    ..Default::default()
                };
                decide(client, ctx, &id, tools, false, input).await
            }
            RequestCommand::Cancel { id } => Ok(client.cancel_request(ctx, &id).await?),
        },
        Command::Allow(command) => match command {
            AllowCommand::Add { account, silicon } => value(
                client
                    .allow(ctx, &AllowanceInput { account, silicon })
                    .await?,
            ),
            AllowCommand::Ls { silicon } => {
                value(client.allowances(ctx, silicon.as_deref()).await?)
            }
            AllowCommand::Rm { account, silicon } => {
                Ok(client.disallow(ctx, &account, silicon.as_deref()).await?)
            }
        },
        Command::Host(command) => match command {
            HostCommand::Ls => value(client.hosts(ctx).await?),
            HostCommand::Show { host } => value(client.host(ctx, &host).await?),
            HostCommand::New { name } => {
                let registration = client.create_host(ctx, &name).await?;
                let path = local::registry_path(store, &backend, &registration.host.id);
                let host = registration.host.clone();
                let registry = silicon_connect_client::local::registry_for_host(
                    registration,
                    &local::scope(&backend, me),
                    ctx.isi.clone(),
                )?;
                registry.save(&path)?;
                let daemon = local::start(&path).await?;
                Ok(json!({"host":host,"daemon":daemon}))
            }
            HostCommand::Rm { host } => {
                let host = client.host(ctx, &host).await?;
                let response = client.delete_host(ctx, &host.id).await?;
                let path = local::registry_path(store, &backend, &host.id);
                if path.exists() {
                    local::stop(&path).await?;
                    std::fs::remove_file(&path)?;
                }
                Ok(response)
            }
        },
        Command::Resource(command) => match command {
            ResourceCommand::Ls { connection, cursor } => value(
                client
                    .resources(ctx, &connection, cursor.as_deref())
                    .await?,
            ),
            ResourceCommand::Templates { connection, cursor } => value(
                client
                    .resource_templates(ctx, &connection, cursor.as_deref())
                    .await?,
            ),
            ResourceCommand::Read { connection, uri } => {
                value(client.read_resource(ctx, &connection, &uri).await?)
            }
        },
        Command::Prompt(command) => match command {
            PromptCommand::Ls { connection, cursor } => {
                value(client.prompts(ctx, &connection, cursor.as_deref()).await?)
            }
            PromptCommand::Get {
                connection,
                prompt,
                input,
            } => value(
                client
                    .get_prompt(ctx, &connection, &prompt, input_object(&input)?)
                    .await?,
            ),
        },
        Command::Completion(CompletionCommand::Get { connection, input }) => value(
            client
                .complete(ctx, &connection, input_object(&input)?)
                .await?,
        ),
        Command::Activity(command) => match command {
            ActivityCommand::Ls { connection } => {
                let id = match connection {
                    Some(connection) => Some(client.connection(ctx, &connection).await?.id),
                    None => None,
                };
                value(client.activity(ctx, id.as_deref()).await?)
            }
            ActivityCommand::Show { id } => value(client.invocation(ctx, &id).await?),
            ActivityCommand::Cancel { id } => value(client.cancel(ctx, &id).await?),
        },
        Command::Asset(command) => match command {
            AssetCommand::Ls { call } => value(client.assets(ctx, &call).await?),
            AssetCommand::Get {
                call,
                index,
                output,
            } => {
                let bytes = client.download_asset(ctx, &call, index).await?;
                let mut options = std::fs::OpenOptions::new();
                options.write(true).create_new(true);
                #[cfg(unix)]
                {
                    use std::os::unix::fs::OpenOptionsExt;
                    options.mode(0o600);
                }
                let mut file = options.open(&output)?;
                if let Err(error) = file.write_all(&bytes).and_then(|()| file.sync_all()) {
                    drop(file);
                    let _ = std::fs::remove_file(&output);
                    return Err(error.into());
                }
                Ok(
                    json!({"saved":true,"output":std::fs::canonicalize(output)?,"size":bytes.len(),"call_id":call,"index":index}),
                )
            }
            AssetCommand::Link { call, index } => {
                let ticket = client.asset_ticket(ctx, &call, index).await?;
                Ok(
                    json!({"url":ticket.url,"expires_at":ticket.expires_at,"call_id":call,"index":index,"note":"Works once, without signing in, until expires_at (60 seconds); your access is checked again when it is used."}),
                )
            }
        },
        Command::Report { message, pr } => {
            let mut output = client.report(ctx, &message, pr.as_deref()).await?;
            if pr.is_none() {
                let repository = output
                    .get("repository_url")
                    .and_then(Value::as_str)
                    .unwrap_or(signin::REPOSITORY)
                    .to_owned();
                if let Some(map) = output.as_object_mut() {
                    map.insert(
                        "contribute".into(),
                        json!(format!(
                            "You can also reproduce the issue and submit a PR at {repository}."
                        )),
                    );
                }
            }
            Ok(output)
        }
        _ => Err(CliError::Input(
            "This command does not need a sign-in; it was routed here by mistake. Report it with silicon-connect report.".into(),
        )),
    }
}

pub(crate) fn input_object(input: &str) -> Result<Value> {
    let text = if input == "-" {
        let mut text = String::new();
        io::stdin().read_to_string(&mut text)?;
        text
    } else if let Some(path) = input.strip_prefix('@') {
        if path.is_empty() {
            return Err(CliError::Input(
                "@ input requires a file path, for example --input @request.json.".into(),
            ));
        }
        std::fs::read_to_string(path)
            .map_err(|e| CliError::Input(format!("Cannot read JSON input file {path}: {e}")))?
    } else {
        input.to_owned()
    };
    let value: Value = serde_json::from_str(&text).map_err(|error| CliError::Input(format!("Input is not valid JSON: {error}. Use --input '{{\"field\":\"value\"}}', @file.json, or - for stdin.")))?;
    if !value.is_object() {
        return Err(CliError::Input("MCP arguments must be a JSON object. Use silicon-connect tool show <connection> <tool> for its schema.".into()));
    }
    Ok(value)
}

fn parse_environment(entries: Vec<String>) -> Result<BTreeMap<String, String>> {
    let mut env = BTreeMap::new();
    for entry in entries {
        let (key, value) = entry
            .split_once('=')
            .ok_or_else(|| CliError::Input("Each --env entry must have KEY=VALUE form.".into()))?;
        if key.is_empty() || key.contains('\0') || value.contains('\0') {
            return Err(CliError::Input(
                "Environment keys must be nonempty and entries cannot contain NUL.".into(),
            ));
        }
        env.insert(key.to_owned(), value.to_owned());
    }
    Ok(env)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn directory_fixture() -> DirectoryEntry {
        serde_json::from_value(json!({"id":"abc","name":"Docs","description":"Suggested provider","category":"Documentation","source":"personal","source_url":"https://provider.example","source_revision":null,"owner":{"uuid":"Own","id":"c:owner","kind":"carbon","display_name":"Owner"},"can_manage":true,"template":{"transport":"http","url":"https://provider.example/mcp","command":null,"args":[],"auth_mode":"per-user"},"version":4,"created_at":1,"updated_at":2})).unwrap()
    }
    fn session_fixture() -> StoredSignIn {
        serde_json::from_value(json!({"format":1,"accounts_url":"http://127.0.0.1:9","app_id":"silicon-connect","backend_url":"","method":"slt","account":{"uuid":"Own","id":"c:owner","kind":"carbon","display_name":"Owner"},"access_token":"fixture","refresh_token":"sar_fixture","expires_at":4102444800i64,"refresh_expires_at":null,"scope":"profile","signed_in_at":1,"refreshed_at":1})).unwrap()
    }

    #[test]
    fn listed_tools_are_one_line_each_and_only_the_usable_ones() {
        let tools = [
            json!({"name":"search","description":"Find mail. Returns threads.\nMore about it.","enabled":true,"approved":true}),
            json!({"name":"send","description":"Send\u{1b}[2J mail","enabled":false,"approved":true}),
            json!({"name":"trash","enabled":false,"approved":false}),
            json!({"name":"long","description":"é".repeat(500)}),
        ];
        let long = format!("long: {}…", "é".repeat(160));
        assert_eq!(
            tool_lines(&tools, false),
            format!("search: Find mail.\n{long}\n2 more that you cannot use: --all")
        );
        assert_eq!(
            tool_lines(&tools, true),
            format!(
                "search: Find mail.\nsend (switched off): Send [2J mail\ntrash (not approved for you)\n{long}"
            )
        );
        assert!(tool_matches(&tools[0], "THREADS") && !tool_matches(&tools[2], "mail"));
    }

    #[test]
    fn template_overrides_control_endpoint_auth_visibility_and_process_arguments() {
        let mut entry = directory_fixture();
        let inherited = ConnectionDraft {
            name: "notes".into(),
            ..Default::default()
        }
        .resolve(Some(&entry))
        .unwrap();
        assert_eq!(
            inherited.url.as_deref(),
            Some("https://provider.example/mcp")
        );
        assert_eq!(inherited.auth_mode, "per-user");
        assert_eq!(inherited.visibility, "invited");
        assert_eq!(inherited.description, "Suggested provider");
        let explicit = ConnectionDraft {
            name: "docs".into(),
            description: Some(String::new()),
            endpoint: Some("https://alternate.example/mcp".into()),
            auth: Some(AuthMode::None),
            ..Default::default()
        }
        .resolve(Some(&entry))
        .unwrap();
        assert_eq!(
            explicit.url.as_deref(),
            Some("https://alternate.example/mcp")
        );
        assert_eq!(explicit.visibility, "invited");
        assert!(explicit.description.is_empty());
        let circle = ConnectionDraft {
            name: "shared".into(),
            visibility: Some("circle".into()),
            ..Default::default()
        }
        .resolve(Some(&entry))
        .unwrap();
        assert_eq!(circle.visibility, "circle");

        let executable = std::env::current_exe()
            .unwrap()
            .to_string_lossy()
            .into_owned();
        entry.template = Some(silicon_connect_client::DirectoryTemplate {
            transport: "stdio".into(),
            url: None,
            command: Some(executable.clone()),
            args: vec!["suggested".into()],
            auth_mode: "shared".into(),
        });
        let missing = ConnectionDraft {
            name: "files".into(),
            host: Some("laptop".into()),
            ..Default::default()
        }
        .resolve(Some(&entry));
        assert!(
            missing
                .unwrap_err()
                .to_string()
                .contains("explicit --command")
        );
        let explicit = ConnectionDraft {
            name: "files".into(),
            host: Some("laptop".into()),
            command: Some(executable.clone()),
            arguments: vec!["chosen".into()],
            ..Default::default()
        }
        .resolve(Some(&entry))
        .unwrap();
        assert_eq!(explicit.args, ["chosen"]);
        let cleared = ConnectionDraft {
            name: "files".into(),
            host: Some("laptop".into()),
            command: Some(executable),
            clear_args: true,
            ..Default::default()
        }
        .resolve(Some(&entry))
        .unwrap();
        assert!(cleared.args.is_empty());
        let http_override = ConnectionDraft {
            name: "remote".into(),
            transport: Some(Transport::Http),
            endpoint: Some("https://other.example/mcp".into()),
            ..Default::default()
        }
        .resolve(Some(&entry))
        .unwrap();
        assert!(http_override.command.is_none() && http_override.args.is_empty());
    }

    #[test]
    fn setup_requires_complete_configuration_and_help_hides_removed_values() {
        let entry = directory_fixture();
        let manual = ConnectionDraft {
            name: "missing".into(),
            transport: Some(Transport::Http),
            ..Default::default()
        }
        .resolve(None);
        assert!(manual.unwrap_err().to_string().contains("--url"));
        let local = ConnectionDraft {
            name: "missing".into(),
            transport: Some(Transport::Stdio),
            command: Some("relative-server".into()),
            host: Some("laptop".into()),
            ..Default::default()
        }
        .resolve(None);
        assert!(
            local
                .unwrap_err()
                .to_string()
                .contains("absolute executable")
        );
        assert!(
            ConnectionDraft {
                name: "bad-http".into(),
                arguments: vec!["unexpected".into()],
                ..Default::default()
            }
            .resolve(Some(&entry))
            .is_err()
        );
        use clap::CommandFactory;
        let mut cli = Cli::command();
        let help = cli
            .find_subcommand_mut("connection")
            .unwrap()
            .find_subcommand_mut("new")
            .unwrap()
            .render_long_help()
            .to_string();
        assert!(help.contains("invited") && help.contains("circle") && help.contains("--dry-run"));
    }

    #[test]
    fn every_command_has_help_and_none_mentions_removed_concepts() {
        use clap::CommandFactory;
        fn visit(command: &mut clap::Command, path: &str, seen: &mut usize) {
            if command.is_hide_set() {
                return;
            }
            let help = command.render_long_help().to_string();
            for removed in ["IAM", "Honeycomb", "--test", "app-bound", "principal"] {
                assert!(
                    !help.contains(removed),
                    "`{path} --help` mentions {removed}:\n{help}"
                );
            }
            if path != "silicon-connect" {
                assert!(command.get_about().is_some(), "`{path}` has no description");
            }
            *seen += 1;
            let names: Vec<String> = command
                .get_subcommands()
                .map(|sub| sub.get_name().to_owned())
                .collect();
            for name in names {
                if name == "help" {
                    continue;
                }
                let sub = command.find_subcommand_mut(&name).unwrap();
                visit(sub, &format!("{path} {name}"), seen);
            }
        }
        let mut seen = 0;
        visit(&mut Cli::command(), "silicon-connect", &mut seen);
        assert!(seen > 60, "only {seen} help pages");
    }

    #[tokio::test]
    async fn directory_edit_uses_current_version_and_template_preview_does_not_create() {
        use axum::{
            Json, Router,
            body::Bytes,
            extract::State,
            http::{Method, Uri},
        };
        use std::sync::{Arc, Mutex};
        type CapturedRequests = Arc<Mutex<Vec<(String, String, Value)>>>;
        async fn request(
            State(requests): State<CapturedRequests>,
            method: Method,
            uri: Uri,
            body: Bytes,
        ) -> Json<Value> {
            let body = if body.is_empty() {
                Value::Null
            } else {
                serde_json::from_slice(&body).unwrap()
            };
            requests
                .lock()
                .unwrap()
                .push((method.to_string(), uri.path().into(), body));
            Json(json!({"data":directory_fixture()}))
        }
        let requests = Arc::new(Mutex::new(Vec::new()));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let client = Client::new(&format!("http://{}", listener.local_addr().unwrap())).unwrap();
        let app = Router::new().fallback(request).with_state(requests.clone());
        let server = tokio::spawn(async move {
            axum::serve(listener, app).await.unwrap();
        });
        let directory = tempfile::tempdir().unwrap();
        let store = Store::at(directory.path().into()).unwrap();
        let session = session_fixture();
        let ctx = RequestContext::authenticated("fixture");
        let file = directory.path().join("entry.json");
        std::fs::write(&file, r#"{"name":"Edited","category":"Docs"}"#).unwrap();
        dispatch(
            &client,
            &ctx,
            &store,
            &session,
            Command::Directory(DirectoryCommand::Set {
                entry: "abc".into(),
                input: format!("@{}", file.display()),
            }),
            false,
        )
        .await
        .unwrap();
        let preview = Cli::try_parse_from([
            "silicon-connect",
            "connection",
            "new",
            "suggested",
            "--from",
            "abc",
            "--auth",
            "none",
            "--dry-run",
        ])
        .unwrap();
        let output = dispatch(&client, &ctx, &store, &session, preview.command, false)
            .await
            .unwrap();
        assert_eq!(output["dry_run"], true);
        assert_eq!(output["connection"]["visibility"], "invited");
        assert_eq!(output["connection"]["url"], "https://provider.example/mcp");
        assert_eq!(output["directory"]["id"], "abc");
        let requests = requests.lock().unwrap();
        assert_eq!(requests.len(), 3);
        assert_eq!(requests[1].0, "PUT");
        assert_eq!(requests[1].2["version"], 4);
        assert_eq!(requests[1].2["input"]["name"], "Edited");
        assert!(
            requests
                .iter()
                .all(|(_, path, _)| path == "/api/v1/directory/abc")
        );
        assert!(!store.directory.exists());
        server.abort();
    }

    #[test]
    fn documented_grammars_parse_and_removed_ones_do_not() {
        let cases = [
            vec!["silicon-connect", "accounts", "--json"],
            vec!["silicon-connect", "login"],
            vec!["silicon-connect", "login", "--open", "--label", "build box"],
            vec!["silicon-connect", "login", "--slt-stdin", "--json"],
            vec!["silicon-connect", "login", "--slt", "slt_x"],
            vec!["silicon-connect", "login", "slt_x"],
            vec!["silicon-connect", "login", "status", "--json"],
            vec!["silicon-connect", "login", "status", "--offline", "--json"],
            vec!["silicon-connect", "logout", "--json"],
            vec!["silicon-connect", "docs"],
            vec!["silicon-connect", "docs", "development", "--json"],
            vec![
                "silicon-connect",
                "completion",
                "get",
                "notes",
                "--input",
                "{}",
            ],
            vec![
                "silicon-connect",
                "connection",
                "new",
                "docs",
                "--transport",
                "http",
                "--url",
                "https://example.test/mcp",
                "--auth",
                "none",
                "--visibility",
                "circle",
            ],
            vec![
                "silicon-connect",
                "connection",
                "set",
                "docs",
                "--visibility",
                "invited",
            ],
            vec![
                "silicon-connect",
                "tool",
                "set",
                "docs",
                "search",
                "--enabled",
                "false",
            ],
            vec![
                "silicon-connect",
                "tool",
                "set",
                "docs",
                "search",
                "--enabled",
                "false",
                "--account",
                "si:researcher",
            ],
            vec![
                "silicon-connect",
                "tool",
                "set",
                "docs",
                "search",
                "--enabled",
                "true",
                "--account",
                "si:researcher",
            ],
            vec![
                "silicon-connect",
                "access",
                "new",
                "docs",
                "--account",
                "c:ada",
            ],
            vec![
                "silicon-connect",
                "access",
                "rm",
                "docs",
                "--account",
                "c:ada",
            ],
            vec!["silicon-connect", "access", "ls"],
            vec![
                "silicon-connect",
                "access",
                "new",
                "docs",
                "--account",
                "team:acme/ops",
                "--tool",
                "search",
                "--role",
                "manage",
            ],
            vec![
                "silicon-connect",
                "connection",
                "set",
                "docs",
                "--visibility",
                "organization:acme",
            ],
            vec!["silicon-connect", "request", "available"],
            vec![
                "silicon-connect",
                "request",
                "new",
                "gmail",
                "--tool",
                "search",
                "--tool",
                "read",
                "--reason",
                "Daily summary",
            ],
            vec![
                "silicon-connect",
                "request",
                "approve",
                "r1",
                "--tool",
                "search",
            ],
            vec!["silicon-connect", "request", "reject", "r1", "--note", "No"],
            vec!["silicon-connect", "request", "cancel", "r1"],
            vec![
                "silicon-connect",
                "directory",
                "release",
                "abc",
                "--message",
                "Docs search",
            ],
            vec!["silicon-connect", "directory", "review", "abc", "--approve"],
            vec![
                "silicon-connect",
                "directory",
                "review",
                "abc",
                "--reject",
                "--note",
                "No answer",
            ],
            vec!["silicon-connect", "allow", "add", "c:ada"],
            vec![
                "silicon-connect",
                "allow",
                "ls",
                "--silicon",
                "si:researcher",
                "--json",
            ],
            vec![
                "silicon-connect",
                "allow",
                "rm",
                "c:ada",
                "--silicon",
                "si:researcher",
            ],
            vec![
                "silicon-connect",
                "directory",
                "share",
                "abc",
                "--account",
                "si:researcher",
            ],
            vec![
                "silicon-connect",
                "directory",
                "unshare",
                "abc",
                "--account",
                "si:researcher",
            ],
            vec!["silicon-connect", "directory", "access", "abc"],
            vec![
                "silicon-connect",
                "account",
                "show",
                "docs",
                "--account",
                "si:researcher",
            ],
            vec![
                "silicon-connect",
                "account",
                "connect",
                "docs",
                "--token",
                "--host-home",
                "/tmp",
            ],
            vec!["silicon-connect", "service", "ls", "--search", "mail"],
            vec![
                "silicon-connect",
                "service",
                "check",
                "gmail",
                "--from",
                "c:ada",
            ],
            vec![
                "silicon-connect",
                "service",
                "connect",
                "notion",
                "--another",
            ],
            vec!["silicon-connect", "service", "request", "Acme Mail"],
            vec![
                "silicon-connect",
                "request",
                "new",
                "gmail",
                "--reason",
                "Mail",
            ],
            vec![
                "silicon-connect",
                "request",
                "new",
                "gmail",
                "--from",
                "c:ada",
                "--permission",
                "read",
                "--reason",
                "Mail",
            ],
            vec![
                "silicon-connect",
                "request",
                "approve",
                "r1",
                "--permission",
                "read",
            ],
            vec!["silicon-connect", "request", "reject", "r1", "--block"],
            vec!["silicon-connect", "asset", "link", "c1", "0"],
            vec![
                "silicon-connect",
                "--connect-backend-url",
                "http://127.0.0.1:4241",
                "--accounts-backend-url",
                "http://localhost:9590",
                "connection",
                "ls",
            ],
            vec!["silicon-connect", "config", "home", "/tmp"],
            vec![
                "silicon-connect",
                "config",
                "set",
                "accounts-backend-url",
                "https://accounts.example",
            ],
        ];
        for case in cases {
            assert!(Cli::try_parse_from(case.clone()).is_ok(), "{case:?}");
        }
        for removed in [
            vec!["silicon-connect", "--test", "t-1", "connection", "ls"],
            vec!["silicon-connect", "session", "ls"],
            vec!["silicon-connect", "iam"],
            // A service is asked of a person; single tools are asked of a connection.
            vec![
                "silicon-connect",
                "request",
                "new",
                "gmail",
                "--from",
                "c:ada",
                "--tool",
                "search_threads",
                "--reason",
                "Mail",
            ],
            vec!["silicon-connect", "directory", "review", "abc", "--reject"],
            vec![
                "silicon-connect",
                "connection",
                "set",
                "docs",
                "--visibility",
                "org",
            ],
            vec!["silicon-connect", "session", "use", "c:ada", "--org", "tos"],
            vec!["silicon-connect", "login", "--slt", "slt_x", "--slt-stdin"],
            vec!["silicon-connect", "login", "slt_x", "--open"],
        ] {
            assert!(Cli::try_parse_from(removed.clone()).is_err(), "{removed:?}");
        }
    }

    #[test]
    fn bundled_docs_describe_silicon_accounts_and_silicon_apps_only() {
        for topic in [DocsTopic::Usage, DocsTopic::Development] {
            let text = topic.content();
            let words: Vec<&str> = text
                .split(|c: char| !c.is_ascii_alphanumeric() && c != '-')
                .collect();
            for removed in ["IAM", "iam", "Honeycomb", "honeycomb", "principal"] {
                assert!(
                    !words.contains(&removed),
                    "`silicon-connect docs {}` mentions {removed}",
                    topic.name()
                );
            }
            for removed in ["--test", "app-bound", "session ls", "--principal"] {
                assert!(
                    !text.contains(removed),
                    "`silicon-connect docs {}` mentions {removed}",
                    topic.name()
                );
            }
        }
        let usage = DocsTopic::Usage.content();
        for needed in [
            "silicon-connect login",
            "silicon-accounts login --app silicon-connect -q | silicon-connect login --slt-stdin",
            "silicon-connect login status --json",
            "silicon-connect logout",
            "silicon-connect accounts --json",
            "silicon-apps install silicon-connect",
            "silicon-connect request new",
            "silicon-connect allow add",
        ] {
            assert!(usage.contains(needed), "usage guide lacks {needed}");
        }
    }

    #[test]
    fn json_arguments_require_object_and_support_file() {
        assert!(input_object("[]").is_err());
        assert!(input_object("invalid").is_err());
        assert_eq!(
            input_object("{\"nested\":{\"x\":true}}").unwrap()["nested"]["x"],
            true
        );
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("input.json");
        std::fs::write(&file, "{\"x\":42}").unwrap();
        assert_eq!(
            input_object(&format!("@{}", file.display())).unwrap()["x"],
            42
        );
    }
}
