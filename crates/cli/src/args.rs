use clap::{Args, Parser, Subcommand, ValueEnum};

const LINKS: &str = "Sign in first:
  Carbons:  silicon-connect login   (approve the code it shows at Silicon Accounts, on any device)
  Silicons: silicon-accounts login --app silicon-connect -q | silicon-connect login --slt-stdin
Then: silicon-connect connection ls, silicon-connect tool ls <connection>, silicon-connect tool call <connection> <tool> --input @args.json

Before signing in: silicon-connect accounts --json (offline), silicon-connect login status --json, silicon-connect docs
Install and updates: silicon-apps install silicon-connect (Silicon Apps keeps it current)
Backend: https://backend.connect.teamofsilicons.com unless --connect-backend-url, SILICON_CONNECT_BACKEND_URL or silicon-connect config set connect-backend-url says otherwise
Repository: https://github.com/teamofsilicons/silicon-connect
Documentation: https://github.com/teamofsilicons/silicon-connect/tree/main/docs
Rust package: https://github.com/teamofsilicons/silicon-connect/tree/main/crates/client
Your Silicon Connect sign-in (login) and a connection's provider account (silicon-connect account) are separate.";

#[derive(Debug, Clone, Parser)]
#[command(
    name = "silicon-connect",
    version,
    about = "Configure MCP connections once and use their tools from any machine, as a Carbon or a Silicon",
    long_about = None,
    after_help = LINKS,
    propagate_version = true
)]
pub struct Cli {
    /// Print compact machine-readable JSON, including structured errors.
    #[arg(long, global = true)]
    pub json: bool,
    /// Silicon Connect backend URL; overrides saved configuration, then https://backend.connect.teamofsilicons.com.
    #[arg(
        long = "connect-backend-url",
        env = "SILICON_CONNECT_BACKEND_URL",
        global = true,
        value_name = "URL"
    )]
    pub backend_url: Option<String>,
    /// Silicon Accounts backend URL; overrides saved configuration, then https://backend.accounts.teamofsilicons.com.
    #[arg(
        long = "accounts-backend-url",
        env = "SILICON_ACCOUNTS_BACKEND_URL",
        global = true,
        value_name = "URL"
    )]
    pub accounts_backend_url: Option<String>,
    #[command(subcommand)]
    pub command: Command,
}

#[derive(Debug, Clone, Subcommand)]
pub enum Command {
    /// Show how Silicon Connect signs in with Silicon Accounts: app id, URLs and version. Offline; no sign-in needed.
    #[command(
        after_help = "Example: silicon-connect accounts --json\nWorks before sign-in, without a network or a home directory, and always exits 0.\nRelated: silicon-connect login --help, silicon-connect login status --json"
    )]
    Accounts,
    /// Sign in to Silicon Connect: Carbons approve a code; Silicons hand over a short-lived token.
    #[command(
        args_conflicts_with_subcommands = true,
        after_help = "Carbon (device flow): silicon-connect login\n  Prints a code and a page; approve the code there, on any device. --open also opens the page here.\nSilicon: silicon-accounts login --app silicon-connect -q | silicon-connect login --slt-stdin\n  The token is single use, lasts 2 minutes and works only for Silicon Connect. --slt <token> and silicon-connect login <token> also work, but put it in the process list.\nThe sign-in is kept for this home and backend (one account each); several identities on one machine use separate homes (SILICON_HOME).\nWith --json, a Carbon sign-in prints one JSON line per step, the last one the result.\nRelated: silicon-connect login status --json, silicon-connect logout, silicon-connect accounts --json"
    )]
    Login(LoginArgs),
    /// Sign out: revoke this machine's sign-in at Silicon Accounts and forget it here.
    #[command(
        after_help = "Example: silicon-connect logout\nOther machines and the website stay signed in. Host daemons keep running: they use their own host tokens.\nRelated: silicon-connect login --help, silicon-connect login status"
    )]
    Logout,
    /// Browse the MCP catalog, keep your own entries and release them publicly.
    #[command(
        subcommand,
        after_help = "Example: silicon-connect directory ls --search files\nReview an entry with directory show before connection new --from. Entries contain no credentials.\nYour entries are visible to you, your custodian (for a Silicon) and accounts you share them with.\nRelated: silicon-connect directory new --help, silicon-connect connection new --help"
    )]
    Directory(DirectoryCommand),
    /// Configure, inspect and share saved MCP connections.
    #[command(
        subcommand,
        after_help = "Example: silicon-connect connection new docs --transport http --url https://provider.example/mcp\nFor local HTTP or stdio, register a host first and pass --host.\nRelated: silicon-connect connection new --help, silicon-connect host --help, silicon-connect account --help, silicon-connect access --help"
    )]
    Connection(ConnectionCommand),
    /// Discover tool schemas, call tools and switch tools on or off.
    #[command(
        subcommand,
        after_help = "Example: silicon-connect tool ls notes\nInspect a tool with show before passing its arguments to call.\nRelated: silicon-connect tool show --help, silicon-connect tool call --help, silicon-connect tool set --help"
    )]
    Tool(ToolCommand),
    /// Connect, inspect or disconnect the provider account a connection uses (not your Silicon Connect sign-in).
    #[command(
        subcommand,
        after_help = "Example: silicon-connect account connect notes\nShared connections run on their owner's provider account; per-user connections need each caller's own.\nRelated: silicon-connect account connect --help, silicon-connect account show --help, silicon-connect login --help"
    )]
    Account(AccountCommand),
    /// Decide who may use or manage a connection: Carbons, Silicons, teams and organizations.
    #[command(
        subcommand,
        after_help = "Example: silicon-connect access new notes --account si:researcher --tool search --tool read_page\nThe connection's owner and managers decide access; people who use it sign in themselves.\nRelated: silicon-connect request --help, silicon-connect connection set --help, silicon-connect allow --help, silicon-connect tool set --help"
    )]
    Access(AccessCommand),
    /// Find services such as Gmail, connect your own, and check what somebody else has.
    #[command(
        subcommand,
        after_help = "Example: silicon-connect service check gmail --from c:ada\nA service that is not ready can be asked for with service request.\nRelated: silicon-connect request new --help, silicon-connect connection ls, silicon-connect tool ls --help"
    )]
    Service(ServiceCommand),
    /// Ask somebody for their service or for tools of a connection, and approve or reject requests.
    #[command(
        subcommand,
        after_help = "Example: silicon-connect request new gmail --from c:ada --permission read --reason 'Summarize customer mail every morning'\nThey get a Ting and allow or refuse it; you get a Ting with the answer.\nRelated: silicon-connect service check --help, silicon-connect request approve --help, silicon-connect access --help"
    )]
    Request(RequestCommand),
    /// Choose who outside your custodian's care may share connections and directory entries with a Silicon.
    #[command(
        subcommand,
        after_help = "Example (as a Silicon): silicon-connect allow add c:ada\nExample (as its custodian): silicon-connect allow add c:ada --silicon si:researcher\nSilicons only receive shares from their custodian, the custodian's other Silicons and the accounts allowed here. Carbons can receive shares from anyone signed in.\nRelated: silicon-connect access new --help, silicon-connect directory share --help"
    )]
    Allow(AllowCommand),
    /// Register and manage machines that serve local MCPs.
    #[command(
        subcommand,
        after_help = "Example: silicon-connect host new laptop\nRun on the machine that will execute the local MCP; host new starts its daemon.\nRelated: silicon-connect connection new --help, silicon-connect daemon --help"
    )]
    Host(HostCommand),
    /// Read the resources and templates an MCP exposes.
    #[command(
        subcommand,
        after_help = "Example: silicon-connect resource ls notes\nRead listed URIs with read; use templates to discover parameterized URIs.\nRelated: silicon-connect resource read --help, silicon-connect resource templates --help, silicon-connect completion get --help"
    )]
    Resource(ResourceCommand),
    /// Discover and expand MCP prompts.
    #[command(
        subcommand,
        after_help = "Example: silicon-connect prompt ls notes\nRead the argument descriptions in the list before expanding a prompt with get.\nRelated: silicon-connect prompt get --help, silicon-connect completion get --help"
    )]
    Prompt(PromptCommand),
    /// Complete MCP prompt or resource-template arguments.
    #[command(
        subcommand,
        after_help = "Example: silicon-connect completion get notes --input @completion.json\nFind prompt names or resource-template URIs first, then build the completion params.\nRelated: silicon-connect completion get --help, silicon-connect prompt ls --help, silicon-connect resource templates --help"
    )]
    Completion(CompletionCommand),
    /// Inspect your calls (and those of Silicons you look after) and cancel one in progress.
    #[command(
        subcommand,
        after_help = "Example: silicon-connect activity ls --connection notes\nUse a returned call ID with show, cancel or asset ls.\nRelated: silicon-connect activity show --help, silicon-connect activity cancel --help, silicon-connect asset --help"
    )]
    Activity(ActivityCommand),
    /// List, save or link files and media a call returned.
    #[command(
        subcommand,
        after_help = "Example: silicon-connect asset ls <call-id>\nPick an index from the list, then save it with asset get or make a one-time link with asset link.\nRelated: silicon-connect asset get --help, silicon-connect asset link --help, silicon-connect activity show --help"
    )]
    Asset(AssetCommand),
    /// Manage the local daemon that serves this machine's registered hosts.
    #[command(
        subcommand,
        after_help = "Example: silicon-connect daemon status\nActs on the host registries of this home and backend.\nRelated: silicon-connect host new --help, silicon-connect daemon start --help"
    )]
    Daemon(DaemonCommand),
    /// View local settings or change home, backend and Silicon Accounts URL.
    #[command(
        subcommand,
        after_help = "Example: silicon-connect config set connect-backend-url https://your-silicon-connect-backend.example\nSettings choose the backend and Silicon Accounts; home chooses an existing storage base.\nRelated: silicon-connect config show, silicon-connect config set --help, silicon-connect config home --help"
    )]
    Config(ConfigCommand),
    /// Read the bundled usage or development guide, offline and without signing in.
    #[command(
        after_help = "Example: silicon-connect docs development\nRelated: silicon-connect --help, silicon-connect config --help"
    )]
    Docs {
        /// Bundled guide to read; development also accepts the alias dev.
        #[arg(value_enum, default_value = "usage")]
        topic: DocsTopic,
    },
    /// Submit a bug report, optionally with a pull request that fixes it.
    #[command(
        after_help = "Example: silicon-connect report 'Tool call fails after refresh' --pr https://github.com/teamofsilicons/silicon-connect/pull/1\nReports without a PR are welcome. Include reproduction steps, never credentials.\nRelated: silicon-connect activity show --help, silicon-connect docs development"
    )]
    Report {
        /// What failed and the steps to reproduce it; leave out credentials.
        message: String,
        /// URL of an optional pull request with a proposed fix.
        #[arg(long)]
        pr: Option<String>,
    },
}

#[derive(Debug, Clone, Args)]
pub struct LoginArgs {
    /// A Silicon's short-lived token (slt_…), same as --slt. Prefer --slt-stdin.
    #[arg(value_name = "SLT", conflicts_with_all = ["slt", "slt_stdin"])]
    pub token: Option<String>,
    /// Sign a Silicon in with this short-lived token from `silicon-accounts login --app silicon-connect -q`.
    #[arg(long, value_name = "TOKEN", conflicts_with = "slt_stdin")]
    pub slt: Option<String>,
    /// Read the short-lived token from stdin (keeps it out of the process list).
    #[arg(long)]
    pub slt_stdin: bool,
    /// Carbons: also open the approval page in this machine's browser.
    #[arg(long, conflicts_with_all = ["token", "slt", "slt_stdin"])]
    pub open: bool,
    /// Carbons: how this machine is named on the approval page (default: silicon-connect CLI on <host name>).
    #[arg(long, value_name = "TEXT", conflicts_with_all = ["token", "slt", "slt_stdin"])]
    pub label: Option<String>,
    #[command(subcommand)]
    pub action: Option<LoginAction>,
}

#[derive(Debug, Clone, Subcommand)]
pub enum LoginAction {
    /// Show who is signed in here: uuid, id, kind and when the sign-in expires.
    #[command(
        after_help = "Example: silicon-connect login status --json\nSigned out: {\"authenticated\":false}. With --json it always exits 0; without it, it exits 1 when signed out.\nBy default it refreshes if needed and asks the backend to confirm the sign-in (verified); --offline only reads the stored sign-in.\nRelated: silicon-connect login --help, silicon-connect logout"
    )]
    Status {
        /// Read only the stored sign-in: no network, no refresh, no writes.
        #[arg(long)]
        offline: bool,
    },
}

#[derive(Debug, Clone, Copy, ValueEnum)]
pub enum Transport {
    /// Connect to an HTTP MCP endpoint; add --host for an endpoint on a registered machine.
    Http,
    /// Launch an explicitly registered process on a registered machine.
    Stdio,
}
#[derive(Debug, Clone, Copy, ValueEnum)]
pub enum AuthMode {
    /// Use the MCP without a provider account.
    None,
    /// Everyone allowed to use the connection runs on its owner's provider account.
    Shared,
    /// Each caller connects their own provider account; never falls back to anyone else's.
    PerUser,
}
/// Who may use a connection: `invited`, `circle`, `organization:<id>` or `team:<org>/<team>`.
fn visibility(value: &str) -> Result<String, String> {
    let group = ["organization:", "team:"]
        .iter()
        .any(|kind| value.strip_prefix(kind).is_some_and(|id| !id.is_empty()));
    if group || matches!(value, "invited" | "circle") {
        Ok(value.to_owned())
    } else {
        Err("use invited, circle, organization:<id> or team:<organization>/<team>".into())
    }
}

impl Transport {
    pub fn value(self) -> &'static str {
        match self {
            Self::Http => "http",
            Self::Stdio => "stdio",
        }
    }
}
impl AuthMode {
    pub fn value(self) -> &'static str {
        match self {
            Self::None => "none",
            Self::Shared => "shared",
            Self::PerUser => "per-user",
        }
    }
}
#[derive(Debug, Clone, Subcommand)]
pub enum DirectoryCommand {
    /// List the public catalog and the personal entries you can see.
    #[command(
        after_help = "Example: silicon-connect directory ls --search database --json\nRelated: silicon-connect directory show --help, silicon-connect directory new --help"
    )]
    Ls {
        /// Search names, descriptions and categories.
        #[arg(long)]
        search: Option<String>,
    },
    /// Review an entry's source and optional connection template.
    #[command(
        after_help = "Example: silicon-connect directory show <entry-id>\nAn entry is a setup suggestion; check its source and executable before use.\nRelated: silicon-connect directory ls, silicon-connect connection new --help"
    )]
    Show {
        /// Exact entry ID from directory ls.
        entry: String,
    },
    /// Add a personal directory entry that you own.
    #[command(
        after_help = "Example: silicon-connect directory new --input @entry.json\nInput: {\"name\":\"Project docs\",\"description\":\"Search our documentation\",\"category\":\"Documentation\",\"source_url\":\"https://provider.example\",\"template\":{\"transport\":\"http\",\"url\":\"https://provider.example/mcp\",\"auth_mode\":\"per-user\"}}\nNever include tokens, headers or environment credentials. Share it with directory share.\nRelated: silicon-connect directory show --help, silicon-connect directory set --help, silicon-connect directory share --help"
    )]
    New {
        /// Complete entry object as inline JSON, @file, or - for stdin.
        #[arg(long)]
        input: String,
    },
    /// Replace an entry you manage, using its current version.
    #[command(
        after_help = "Example: silicon-connect directory set <entry-id> --input @entry.json\nTakes the same complete object as directory new. Community entries are read-only.\nRelated: silicon-connect directory new --help, silicon-connect directory show --help, silicon-connect directory rm --help"
    )]
    Set {
        /// Exact ID of an entry you manage.
        entry: String,
        /// Replacement entry object as inline JSON, @file, or - for stdin.
        #[arg(long)]
        input: String,
    },
    /// Delete an entry you manage; connections made from it stay.
    #[command(
        after_help = "Example: silicon-connect directory rm <entry-id>\nRelated: silicon-connect directory show --help, silicon-connect connection ls"
    )]
    Rm {
        /// Exact ID of an entry you manage.
        entry: String,
    },
    /// Share a personal entry with a Carbon or Silicon.
    #[command(
        after_help = "Example: silicon-connect directory share <entry-id> --account c:ada\nSharing with a Silicon you do not look after needs that Silicon (or its custodian) to allow you first: silicon-connect allow add.\nRelated: silicon-connect directory access --help, silicon-connect directory unshare --help"
    )]
    Share {
        /// Exact ID of an entry you manage.
        entry: String,
        /// The Carbon or Silicon, by id (c:ada, si:researcher) or uuid.
        #[arg(long, value_name = "ID")]
        account: String,
    },
    /// Stop sharing a personal entry with an account.
    #[command(
        after_help = "Example: silicon-connect directory unshare <entry-id> --account c:ada\nRelated: silicon-connect directory access --help, silicon-connect directory share --help"
    )]
    Unshare {
        /// Exact ID of an entry you manage.
        entry: String,
        /// The account to remove, by id or uuid (see directory access).
        #[arg(long, value_name = "ID")]
        account: String,
    },
    /// Ask the Silicon Connect team to publish an entry in the public catalog.
    #[command(
        after_help = "Example: silicon-connect directory release <entry-id> --message 'Read-only search over our public docs'\nReviewers check the exact version you submit. After approval everyone can find it; your later edits stay personal until you ask again.\nRelated: silicon-connect directory show --help, silicon-connect directory withdraw --help"
    )]
    Release {
        /// Exact ID of an entry you manage.
        entry: String,
        /// What reviewers should know: what it does, who runs it, how to test it.
        #[arg(long, default_value = "")]
        message: String,
    },
    /// Withdraw a release request, or take a published entry out of the public catalog.
    #[command(
        after_help = "Example: silicon-connect directory withdraw <entry-id>\nYour personal entry and existing connections stay.\nRelated: silicon-connect directory release --help, silicon-connect directory rm --help"
    )]
    Withdraw {
        /// Exact ID of an entry you manage.
        entry: String,
    },
    /// Reviewers: list the entries waiting for a public release.
    #[command(
        after_help = "Example: silicon-connect directory reviews --json\nRelated: silicon-connect directory review --help"
    )]
    Reviews,
    /// Reviewers: approve or reject the submitted version of an entry.
    #[command(
        after_help = "Example: silicon-connect directory review <entry-id> --approve\nReject: silicon-connect directory review <entry-id> --reject --note 'The endpoint does not answer'\nThe creator gets a Ting with your note.\nRelated: silicon-connect directory reviews"
    )]
    Review {
        /// Entry ID from directory reviews.
        entry: String,
        /// Publish the submitted version.
        #[arg(long, conflicts_with = "reject", required_unless_present = "reject")]
        approve: bool,
        /// Decline it; say why with --note.
        #[arg(long, requires = "note")]
        reject: bool,
        /// Note for the creator.
        #[arg(long, default_value = "")]
        note: String,
    },
    /// List the accounts a personal entry is shared with.
    #[command(
        after_help = "Example: silicon-connect directory access <entry-id> --json\nRelated: silicon-connect directory share --help, silicon-connect directory unshare --help"
    )]
    Access {
        /// Exact ID of an entry you manage.
        entry: String,
    },
}

#[derive(Debug, Clone, Subcommand)]
pub enum ConnectionCommand {
    /// Approve, on its machine, a local connection created elsewhere (for example on the website).
    #[command(
        after_help = "Example: silicon-connect connection register desktop\nRun on the registered host, signed in as the owner of both the host and the connection.\nRelated: silicon-connect connection show --help, silicon-connect host show --help, silicon-connect daemon status"
    )]
    Register {
        /// Local connection name or ID from connection ls.
        connection: String,
        /// Local-only process environment. Repeat KEY=VALUE; values are never uploaded.
        #[arg(long = "env")]
        environment: Vec<String>,
    },
    /// Create a remote or local MCP connection that you own.
    #[command(
        after_help = "Example: silicon-connect connection new docs --transport http --url https://provider.example/mcp --auth none\nFrom the directory: silicon-connect connection new docs --from <entry-id> --dry-run\nLocal stdio: silicon-connect connection new files --host laptop --transport stdio --command /absolute/path/to/server --arg /absolute/path/to/config\nFlags override directory defaults. Local connections need a host you registered and are approved on it as they are created. Directory stdio templates still need an explicit absolute --command.\nOrganization: silicon-connect connection new docs --owner organization:acme --transport http --url https://provider.example/mcp\nNew connections are visible to you only (invited) until you add others with access new or choose another --visibility.\nRelated: silicon-connect directory show --help, silicon-connect host new --help, silicon-connect account connect --help, silicon-connect access new --help"
    )]
    New {
        /// Connection name to use in later commands (unique among your connections).
        name: String,
        /// Optional description shown with the connection.
        #[arg(long)]
        description: Option<String>,
        /// Directory entry ID to use as defaults; inspect it with directory show.
        #[arg(long)]
        from: Option<String>,
        /// HTTP endpoint or local process; required without --from.
        #[arg(long, value_enum, required_unless_present = "from")]
        transport: Option<Transport>,
        /// MCP endpoint URL (not the Silicon Connect backend).
        #[arg(long = "url")]
        endpoint: Option<String>,
        /// Registered host name or ID. Required for stdio or local HTTP.
        #[arg(long)]
        host: Option<String>,
        /// Executable to launch on the registered host; never run through a shell.
        #[arg(long)]
        command: Option<String>,
        /// One process argument; repeat. Any --arg replaces all template arguments.
        #[arg(long = "arg", allow_hyphen_values = true)]
        arguments: Vec<String>,
        /// Drop every suggested process argument from the directory template.
        #[arg(long, conflicts_with = "arguments")]
        clear_args: bool,
        /// Process environment entry KEY=VALUE (local stdio only). Keep secrets out of shell history.
        #[arg(long = "env")]
        environment: Vec<String>,
        /// Provider account mode; inherits the template's, otherwise none.
        #[arg(long, value_enum)]
        auth: Option<AuthMode>,
        /// Create it for an organization or team you manage: organization:<id> or team:<organization>/<team>.
        #[arg(long, value_name = "GROUP")]
        owner: Option<String>,
        /// Who may use it besides those you invite: invited (default), circle (your own people), organization:<id> or team:<organization>/<team>.
        #[arg(long, value_parser = visibility)]
        visibility: Option<String>,
        /// Print the resolved configuration without creating or registering anything.
        #[arg(long)]
        dry_run: bool,
    },
    /// List the connections you can use: yours, those of Silicons you look after, your organizations' and those shared with you.
    #[command(
        after_help = "Example: silicon-connect connection ls --json\nEach connection's access field says why you see it: owner, custodian, manager, group_manager, group_member, circle or invited. allowed_tools lists the only tools you were approved for.\nRelated: silicon-connect connection show --help, silicon-connect connection new --help, silicon-connect tool ls --help"
    )]
    Ls,
    /// Show a connection's configuration, status and provider account, never credentials.
    #[command(
        after_help = "Example: silicon-connect connection show notes\nRelated: silicon-connect connection ls, silicon-connect connection set --help, silicon-connect account show --help"
    )]
    Show {
        /// Connection name or ID from connection ls.
        connection: String,
    },
    /// Rename, describe or change the visibility of a connection you manage.
    #[command(
        after_help = "Example: silicon-connect connection set notes --name team-notes --visibility circle\nGive at least one of --name, --description or --visibility. Use access new to invite specific accounts.\nRelated: silicon-connect connection show --help, silicon-connect access new --help, silicon-connect connection rm --help"
    )]
    Set {
        /// Connection name or ID you manage.
        connection: String,
        /// New connection name.
        #[arg(long)]
        name: Option<String>,
        /// New description; an empty string clears it.
        #[arg(long)]
        description: Option<String>,
        /// New visibility: invited, circle, organization:<id> or team:<organization>/<team>.
        #[arg(long, value_parser = visibility)]
        visibility: Option<String>,
    },
    /// Delete a connection you own, with its access, policies, saved provider accounts and the results of its calls.
    #[command(
        after_help = "Example: silicon-connect connection rm notes\nQueued calls on it are cancelled; on its host it is also removed from the local allowlist.\nRelated: silicon-connect connection show --help, silicon-connect access rm --help, silicon-connect account disconnect --help"
    )]
    Rm {
        /// Connection name or ID you manage.
        connection: String,
    },
}

#[derive(Debug, Clone, Subcommand)]
pub enum ToolCommand {
    /// List the tools you can use: one line each, with its name and what it does.
    #[command(
        after_help = "Example: silicon-connect tool ls notes --search delete\ntool show gives one tool's schemas. --json prints everything the provider sends, a page at a time: if the result has nextCursor, pass it unchanged with --cursor for the next page.\nRelated: silicon-connect tool show --help, silicon-connect tool call --help, silicon-connect tool set --help"
    )]
    Ls {
        /// Connection name or ID from connection ls.
        connection: String,
        /// Only tools with this text in their name or description, in any case.
        #[arg(long, value_name = "TEXT")]
        search: Option<String>,
        /// Also list tools you cannot use, and why.
        #[arg(long)]
        all: bool,
        /// Opaque nextCursor from a previous tool ls --json result.
        #[arg(long)]
        cursor: Option<String>,
    },
    /// Show one tool's input and output schema before calling it.
    #[command(
        after_help = "Example: silicon-connect tool show notes search\nBuild the JSON arguments for tool call from the input schema.\nRelated: silicon-connect tool ls --help, silicon-connect tool call --help"
    )]
    Show {
        /// Connection name or ID from connection ls.
        connection: String,
        /// Exact tool name from tool ls.
        tool: String,
    },
    /// Call a tool once. Input: JSON, @file.json or - for stdin. Changes are never retried automatically.
    #[command(
        after_help = "Example: silicon-connect tool call notes search --input '{\"query\":\"release\"}'\nFile: silicon-connect tool call notes search --input @request.json\nStdin: printf '%s\\n' '{\"query\":\"release\"}' | silicon-connect tool call notes search --input -\nCheck the tool's schema first. If waiting stops or the outcome is unknown, inspect activity before trying again.\nRelated: silicon-connect tool show --help, silicon-connect activity ls --help, silicon-connect activity cancel --help, silicon-connect asset ls --help"
    )]
    Call {
        /// Connection name or ID from connection ls.
        connection: String,
        /// Exact tool name from tool ls.
        tool: String,
        /// Tool arguments as a JSON object, @path to a JSON file, or - for stdin.
        #[arg(long, default_value = "{}", allow_hyphen_values = true)]
        input: String,
        /// Stable key for one logical call; reusing it with different input is refused.
        #[arg(long)]
        idempotency_key: Option<String>,
        /// Maximum execution time in milliseconds (100 to 600000).
        #[arg(long)]
        timeout_ms: Option<u64>,
    },
    /// Switch a tool on or off for everyone, or for one account. Connection-wide offs always win.
    #[command(
        after_help = "Example: silicon-connect tool set notes delete_note --enabled false --account si:researcher\nFor connections you manage. Leave out --account to apply to everyone. An account's --enabled true never overrides a connection-wide false, and a policy never grants access.\nRelated: silicon-connect tool ls --help, silicon-connect access new --help, silicon-connect connection show --help"
    )]
    Set {
        /// Connection name or ID you manage.
        connection: String,
        /// Exact MCP tool name.
        tool: String,
        /// true to allow, false to deny, within the chosen scope.
        #[arg(long, action = clap::ArgAction::Set)]
        enabled: bool,
        /// Limit the policy to one Carbon or Silicon (c:/si: id or uuid); leave out for everyone.
        #[arg(long, value_name = "ID")]
        account: Option<String>,
    },
}

#[derive(Debug, Clone, Subcommand)]
pub enum AccountCommand {
    /// Connect your provider account (or, as its manager, a connection's shared one), or start provider consent.
    #[command(
        after_help = "Example: silicon-connect account connect notes\nRemote OAuth returns a consent URL to open in a browser. Some providers (GitHub, Google) need an OAuth app you register with them first: use https://backend.connect.teamofsilicons.com/oauth/callback as its callback URL, then pass --client-id and, when it has one, --client-secret.\nManual HTTP credential: silicon-connect account connect notes --input @credentials.json\nThe file holds {\"kind\":\"bearer\",\"secret\":\"...\"} or {\"kind\":\"header\",\"header_name\":\"X-API-Key\",\"secret\":\"...\"}.\nLocal connections are set up on their host: HTTP takes bearer/header; stdio takes {\"kind\":\"env\",\"env\":{\"API_TOKEN\":\"...\"}}. A shared local connection with no input uses the host's existing application account.\nSigned in with another home on the host's machine? Point --host-home at the home that registered the host.\nRelated: silicon-connect account show --help, silicon-connect account disconnect --help, silicon-connect connection new --help"
    )]
    Connect {
        /// Connection name or ID with shared or per-user authentication.
        connection: String,
        /// Credential JSON object, @protected-file, or - for stdin; not with --token or --client-id.
        #[arg(long, allow_hyphen_values = true)]
        input: Option<String>,
        /// Prompt for a bearer token without echo; not with --input or --client-id.
        #[arg(long)]
        token: bool,
        /// OAuth client ID you registered with the provider (remote OAuth only).
        #[arg(long)]
        client_id: Option<String>,
        /// Prompt for that client's secret without echo, when the provider issued one.
        #[arg(long, requires = "client_id")]
        client_secret: bool,
        /// Local connections: the home on this machine that registered the host (default: this home).
        #[arg(long, value_name = "DIR")]
        host_home: Option<std::path::PathBuf>,
    },
    /// Disconnect your provider account, a shared one you manage, or that of a Silicon you look after, and erase the results of its calls.
    #[command(
        after_help = "Example: silicon-connect account disconnect notes\nCustodian: silicon-connect account disconnect notes --account si:researcher (remote connections).\nShared mode disconnects the shared account; per-user mode only the chosen account's.\nRelated: silicon-connect account show --help, silicon-connect account connect --help"
    )]
    Disconnect {
        /// Connection name or ID from connection ls.
        connection: String,
        /// A Silicon you look after, by si: id or uuid (default: yourself).
        #[arg(long, value_name = "ID")]
        account: Option<String>,
        /// Local connections: the home on this machine that registered the host.
        #[arg(long, value_name = "DIR")]
        host_home: Option<std::path::PathBuf>,
    },
    /// Show whose provider account a connection uses for you, without its credentials.
    #[command(
        after_help = "Example: silicon-connect account show notes\nCustodian: silicon-connect account show notes --account si:researcher\nA saved credential alone does not prove the provider still accepts it.\nRelated: silicon-connect account connect --help, silicon-connect account disconnect --help, silicon-connect tool ls --help"
    )]
    Show {
        /// Connection name or ID from connection ls.
        connection: String,
        /// A Silicon you look after, by si: id or uuid (default: yourself).
        #[arg(long, value_name = "ID")]
        account: Option<String>,
        /// Local connections: the home on this machine that registered the host.
        #[arg(long, value_name = "DIR")]
        host_home: Option<std::path::PathBuf>,
    },
}

#[derive(Debug, Clone, Subcommand)]
pub enum AccessCommand {
    /// Let a Carbon, Silicon, team or organization use or manage a connection you manage.
    #[command(
        after_help = "Example: silicon-connect access new notes --account si:researcher --tool search\nTeam: silicon-connect access new notes --account team:acme/support\nManager: silicon-connect access new notes --account c:ada --role manage\nLeave out --tool to allow every enabled tool. Running it again replaces the role and tools. Managers can also change the connection and its access; only the owner can appoint managers or delete it.\nA Silicon you do not look after must allow you first (silicon-connect allow add, run by it or its custodian); Carbons can always be added.\nRelated: silicon-connect access ls --help, silicon-connect request --help, silicon-connect tool set --help"
    )]
    New {
        /// Connection name or ID you manage.
        connection: String,
        /// c:ada, si:researcher, a uuid, team:<organization>/<team> or organization:<id>.
        #[arg(long, value_name = "ID")]
        account: String,
        /// Allow only this tool; repeat for more (default: every enabled tool).
        #[arg(long = "tool", value_name = "TOOL")]
        tools: Vec<String>,
        /// use, or manage to also change the connection and its access.
        #[arg(long, value_parser = ["use", "manage"], default_value = "use")]
        role: String,
    },
    /// List who may use a connection you manage, or all of them.
    #[command(
        after_help = "Example: silicon-connect access ls notes\nWithout a connection it lists every connection you manage with its access.\nRelated: silicon-connect access new --help, silicon-connect access rm --help, silicon-connect connection show --help"
    )]
    Ls {
        /// Connection name or ID you manage (default: all of them).
        connection: Option<String>,
    },
    /// Remove an account's, team's or organization's access to a connection.
    #[command(
        after_help = "Example: silicon-connect access rm notes --account si:researcher\nA connection with visibility circle stays usable by the owner's own people; check connection show.\nRelated: silicon-connect access ls --help, silicon-connect connection set --help, silicon-connect tool set --help"
    )]
    Rm {
        /// Connection name or ID you manage.
        connection: String,
        /// Who to remove, as shown by access ls.
        #[arg(long, value_name = "ID")]
        account: String,
    },
}

#[derive(Debug, Clone, Subcommand)]
pub enum ServiceCommand {
    /// List every service, and whether it can be connected now.
    #[command(
        after_help = "Example: silicon-connect service ls --search mail --json\nRelated: silicon-connect service show --help, silicon-connect service request --help"
    )]
    Ls {
        /// Show only services whose name, description or category contains this.
        #[arg(long)]
        search: Option<String>,
    },
    /// Show one service with the permissions you can ask for.
    #[command(
        after_help = "Example: silicon-connect service show gmail\nRelated: silicon-connect request new --help, silicon-connect service check --help"
    )]
    Show {
        /// Service from service ls.
        service: String,
    },
    /// Check whether somebody connected a service, and what you may do with it.
    #[command(
        after_help = "Example: silicon-connect service check gmail --from c:ada --json\nconnection_id is what tool ls and tool call take; it appears once you may use something.\nRelated: silicon-connect request new --help, silicon-connect tool ls --help"
    )]
    Check {
        /// Service from service ls.
        service: String,
        /// Whose: a c: or si: id (default: your custodian).
        #[arg(long, value_name = "ACCOUNT")]
        from: Option<String>,
    },
    /// Connect a service of your own and print the page where you sign in to it.
    #[command(
        after_help = "Example: silicon-connect service connect notion\nOpen authorization_url and sign in with the provider; account show <connection> then says connected: true and sign_in_again: false.\nRelated: silicon-connect account show --help, silicon-connect access new --help"
    )]
    Connect {
        /// Service from service ls.
        service: String,
        /// Connect one more account of a service you already connected.
        #[arg(long)]
        another: bool,
        /// Use an OAuth app of your own; the secret is asked for without showing it.
        #[arg(long, value_name = "CLIENT_ID")]
        client_id: Option<String>,
        /// Your own server, for a service whose service show has an address.
        #[arg(long, value_name = "ADDRESS", requires = "client_id")]
        address: Option<String>,
    },
    /// Ask for a service that is not ready or not listed. You get a Ting when it is.
    #[command(
        after_help = "Example: silicon-connect service request 'Acme Mail' --note 'For invoices'\nRelated: silicon-connect service ls --help, silicon-connect service cancel --help"
    )]
    Request {
        /// Service from service ls, or the name of one that is not listed.
        service: String,
        /// What you need it for.
        #[arg(long, default_value = "")]
        note: String,
    },
    /// Stop waiting for a service.
    #[command(
        after_help = "Example: silicon-connect service cancel acme-mail\nRelated: silicon-connect service request --help"
    )]
    Cancel {
        /// Service you asked for.
        service: String,
    },
}
#[derive(Debug, Clone, Subcommand)]
pub enum RequestCommand {
    /// List connections you can ask permission for, with their tools.
    #[command(
        after_help = "Example: silicon-connect request available --json\nThese belong to your own people or your organizations. tools is empty until a manager has listed the connection's tools once.\nRelated: silicon-connect request new --help, silicon-connect connection ls"
    )]
    Available,
    /// Ask somebody for a service of theirs, or for single tools of a connection.
    #[command(
        after_help = "Example: silicon-connect request new gmail --from c:ada --permission read --reason 'Summarize customer mail every morning'\nAny Silicon can ask anybody. They need not have connected the service yet: give them the url in the answer, where they connect it and allow you.\nSingle tools of a connection from request available: silicon-connect request new notes --tool search --reason 'Find meeting notes'. --tool '*' asks for every tool.\nAsk for the least the work needs. One request per person and service can wait at a time.\nRelated: silicon-connect service show --help, silicon-connect service check --help, silicon-connect request cancel --help"
    )]
    New {
        /// Service from service ls; with --tool, a connection name or ID from request available.
        #[arg(value_name = "SERVICE_OR_CONNECTION")]
        target: String,
        /// Whose service: a c: or si: id (default: your custodian).
        #[arg(long, value_name = "ACCOUNT", conflicts_with = "tools")]
        from: Option<String>,
        /// Permission from service show; repeat for more (default: all of them).
        #[arg(
            long = "permission",
            value_name = "PERMISSION",
            conflicts_with = "tools"
        )]
        permissions: Vec<String>,
        /// Single tool of a connection; repeat for more.
        #[arg(long = "tool", value_name = "TOOL")]
        tools: Vec<String>,
        /// What you will use them for; the managers read this.
        #[arg(long)]
        reason: String,
    },
    /// List the requests you made and those you can decide.
    #[command(
        after_help = "Example: silicon-connect request ls --json\ncan_decide marks requests that wait for your answer.\nRelated: silicon-connect request show --help, silicon-connect request approve --help"
    )]
    Ls,
    /// Show one request with the state of each tool.
    #[command(
        after_help = "Example: silicon-connect request show <request-id>\nRelated: silicon-connect request approve --help, silicon-connect request reject --help"
    )]
    Show {
        /// Request ID from request ls or the Ting.
        id: String,
    },
    /// Approve the waiting tools of a request, or only the ones you name.
    #[command(
        after_help = "Example: silicon-connect request approve <request-id> --tool search_threads\nTools you leave out keep waiting; answer them with request reject. The requester gets a Ting.\nRelated: silicon-connect request show --help, silicon-connect request reject --help, silicon-connect access rm --help"
    )]
    Approve {
        /// Request ID from request ls or the Ting.
        id: String,
        /// Approve only this tool or permission; repeat for more (default: all that wait).
        #[arg(long = "tool", visible_alias = "permission", value_name = "TOOL")]
        tools: Vec<String>,
        /// For a service you connected more than once: the connection to use.
        #[arg(long)]
        connection: Option<String>,
        /// Optional note for the requester.
        #[arg(long, default_value = "")]
        note: String,
    },
    /// Reject the waiting tools of a request, or only the ones you name.
    #[command(
        after_help = "Example: silicon-connect request reject <request-id> --note 'Use the shared inbox instead'\nRelated: silicon-connect request show --help, silicon-connect request approve --help"
    )]
    Reject {
        /// Request ID from request ls or the Ting.
        id: String,
        /// Reject only this tool or permission; repeat for more (default: all that wait).
        #[arg(long = "tool", visible_alias = "permission", value_name = "TOOL")]
        tools: Vec<String>,
        /// Also refuse whatever this account asks later, until you give it access yourself.
        #[arg(long)]
        block: bool,
        /// Optional note for the requester.
        #[arg(long, default_value = "")]
        note: String,
    },
    /// Withdraw a request you made that still waits.
    #[command(
        after_help = "Example: silicon-connect request cancel <request-id>\nRelated: silicon-connect request ls, silicon-connect request new --help"
    )]
    Cancel {
        /// Request ID from request ls.
        id: String,
    },
}

#[derive(Debug, Clone, Subcommand)]
pub enum AllowCommand {
    /// Allow an account to share connections and directory entries with a Silicon.
    #[command(
        after_help = "Example (as a Silicon): silicon-connect allow add c:ada\nExample (as its custodian): silicon-connect allow add c:ada --silicon si:researcher\nRelated: silicon-connect allow ls --help, silicon-connect allow rm --help, silicon-connect access new --help"
    )]
    Add {
        /// The account to allow, by id (c:ada, si:helper) or uuid.
        account: String,
        /// A Silicon you look after (default: yourself, when you are a Silicon).
        #[arg(long, value_name = "ID")]
        silicon: Option<String>,
    },
    /// List the accounts a Silicon accepts shares from.
    #[command(
        after_help = "Example: silicon-connect allow ls --silicon si:researcher --json\nRelated: silicon-connect allow add --help, silicon-connect allow rm --help"
    )]
    Ls {
        /// A Silicon you look after (default: yourself, when you are a Silicon).
        #[arg(long, value_name = "ID")]
        silicon: Option<String>,
    },
    /// Stop accepting new shares from an account; what it already shared stays until its owner removes it.
    #[command(
        after_help = "Example: silicon-connect allow rm c:ada --silicon si:researcher\nRelated: silicon-connect allow ls --help, silicon-connect access rm --help"
    )]
    Rm {
        /// The account, by id or uuid (see allow ls).
        account: String,
        /// A Silicon you look after (default: yourself, when you are a Silicon).
        #[arg(long, value_name = "ID")]
        silicon: Option<String>,
    },
}

#[derive(Debug, Clone, Subcommand)]
pub enum HostCommand {
    /// Register this machine as a host and start its background daemon.
    #[command(
        after_help = "Example: silicon-connect host new laptop\nThen create a local connection with --host laptop. The MCP application must be available on this machine.\nRelated: silicon-connect connection new --help, silicon-connect host show --help, silicon-connect daemon status"
    )]
    New {
        /// Name for this host (letters, digits, - and _).
        name: String,
    },
    /// List the hosts you registered and those of Silicons you look after.
    #[command(
        after_help = "Example: silicon-connect host ls --json\nRelated: silicon-connect host show --help, silicon-connect host new --help, silicon-connect daemon status"
    )]
    Ls,
    /// Show a host's connectivity and owner.
    #[command(
        after_help = "Example: silicon-connect host show laptop\nRelated: silicon-connect host ls, silicon-connect daemon status, silicon-connect daemon start"
    )]
    Show {
        /// Host name or ID from host ls.
        host: String,
    },
    /// Revoke a host and disconnect its daemon (its owner, or the custodian of a Silicon owner).
    #[command(
        after_help = "Example: silicon-connect host rm laptop\nUse daemon stop to pause local execution without revoking the host.\nRelated: silicon-connect host show --help, silicon-connect daemon stop, silicon-connect connection rm --help"
    )]
    Rm {
        /// Host name or ID from host ls.
        host: String,
    },
}

#[derive(Debug, Clone, Subcommand)]
pub enum ResourceCommand {
    /// List the resources an MCP makes available.
    #[command(
        after_help = "Example: silicon-connect resource ls notes\nPass nextCursor unchanged with --cursor for the next page. Read a listed URI with resource read.\nRelated: silicon-connect resource read --help, silicon-connect resource templates --help"
    )]
    Ls {
        /// Connection name or ID from connection ls.
        connection: String,
        /// Opaque nextCursor from a previous resource ls result.
        #[arg(long)]
        cursor: Option<String>,
    },
    /// List URI templates for parameterized resources.
    #[command(
        after_help = "Example: silicon-connect resource templates notes\nFill in a template, then pass the resulting URI to resource read.\nRelated: silicon-connect resource read --help, silicon-connect completion get --help, silicon-connect resource ls --help"
    )]
    Templates {
        /// Connection name or ID from connection ls.
        connection: String,
        /// Opaque nextCursor from a previous resource templates result.
        #[arg(long)]
        cursor: Option<String>,
    },
    /// Read a resource URI, keeping text, media and metadata.
    #[command(
        after_help = "Example: silicon-connect resource read notes 'notes://recent'\nUse a URI the MCP listed or one built from its resource templates.\nRelated: silicon-connect resource ls --help, silicon-connect resource templates --help, silicon-connect asset ls --help"
    )]
    Read {
        /// Connection name or ID from connection ls.
        connection: String,
        /// Exact MCP resource URI, not a local file name.
        uri: String,
    },
}

#[derive(Debug, Clone, Subcommand)]
pub enum PromptCommand {
    /// List available prompts and their argument descriptions.
    #[command(
        after_help = "Example: silicon-connect prompt ls notes\nPass nextCursor unchanged with --cursor for the next page.\nRelated: silicon-connect prompt get --help, silicon-connect completion get --help"
    )]
    Ls {
        /// Connection name or ID from connection ls.
        connection: String,
        /// Opaque nextCursor from a previous prompt ls result.
        #[arg(long)]
        cursor: Option<String>,
    },
    /// Expand a prompt with its arguments (JSON, @file or -).
    #[command(
        after_help = "Example: silicon-connect prompt get notes summarize --input '{\"text\":\"Release notes\"}'\nUse a prompt and arguments from prompt ls; the result is the MCP's expanded prompt.\nRelated: silicon-connect prompt ls --help, silicon-connect completion get --help"
    )]
    Get {
        /// Connection name or ID from connection ls.
        connection: String,
        /// Exact prompt name from prompt ls.
        prompt: String,
        /// Prompt arguments as a JSON object of strings, @path to a JSON file, or - for stdin.
        #[arg(long, default_value = "{}", allow_hyphen_values = true)]
        input: String,
    },
}

#[derive(Debug, Clone, Subcommand)]
pub enum ActivityCommand {
    /// List recent calls: yours and those of Silicons you look after.
    #[command(
        after_help = "Example: silicon-connect activity ls --connection notes\nUse a returned call ID with activity show, activity cancel or asset ls. Connection owners do not see other accounts' calls.\nRelated: silicon-connect activity show --help, silicon-connect activity cancel --help, silicon-connect asset ls --help"
    )]
    Ls {
        /// Only calls on this connection (name or ID).
        #[arg(long)]
        connection: Option<String>,
    },
    /// Show one call's status and result.
    #[command(
        after_help = "Example: silicon-connect activity show <call-id> --json\nA result is erased after 30 days, or when its connection is deleted or its provider account disconnected. Then result is null and result_expired is true.\nRelated: silicon-connect activity ls --help, silicon-connect activity cancel --help, silicon-connect asset ls --help"
    )]
    Show {
        /// Call ID from a call or activity ls.
        id: String,
    },
    /// Ask to cancel a call; completed effects at the provider cannot be undone.
    #[command(
        after_help = "Example: silicon-connect activity cancel <call-id>\nCheck the resulting status; cancellation is best effort and does not roll back provider effects.\nRelated: silicon-connect activity ls --help, silicon-connect activity show --help"
    )]
    Cancel {
        /// Call ID from activity ls or the call's own output.
        id: String,
    },
}

#[derive(Debug, Clone, Subcommand)]
pub enum DaemonCommand {
    /// Start the daemon for the hosts registered in this home and backend.
    #[command(
        after_help = "Example: silicon-connect daemon start\nUses existing host registries; register a new host with host new.\nRelated: silicon-connect daemon status, silicon-connect host new --help, silicon-connect connection register --help"
    )]
    Start,
    /// Check whether each local host's daemon runs and reaches the backend.
    #[command(
        after_help = "Example: silicon-connect daemon status\nRelated: silicon-connect daemon start, silicon-connect daemon stop, silicon-connect host show --help"
    )]
    Status,
    /// Stop this home's daemons without revoking the hosts.
    #[command(
        after_help = "Example: silicon-connect daemon stop\nLocal connections cannot run while their daemon is stopped; daemon start resumes.\nRelated: silicon-connect daemon status, silicon-connect daemon start, silicon-connect host rm --help"
    )]
    Stop,
    /// Run the daemon in the foreground (used by background launch).
    #[command(hide = true)]
    Run {
        /// Absolute path to this host's protected registry.json file.
        #[arg(long)]
        registry: std::path::PathBuf,
    },
}

#[derive(Debug, Clone, Subcommand)]
pub enum ConfigCommand {
    /// Use an existing directory as the base home for this CLI context.
    #[command(
        after_help = "Example: silicon-connect config home /existing/work-directory\nThe directory must exist. Sign-ins and host registries are not copied to the new home.\nRelated: silicon-connect config show, silicon-connect config set --help, silicon-connect login --help"
    )]
    Home {
        /// Existing storage base; Silicon Connect uses its .silicon-connect/dir subdirectory.
        location: std::path::PathBuf,
    },
    /// Print the non-secret local settings and where state is stored.
    #[command(
        after_help = "Example: silicon-connect config show --json\nRelated: silicon-connect config set --help, silicon-connect config home --help, silicon-connect accounts --json"
    )]
    Show,
    /// Save the address of the Silicon Connect or the Silicon Accounts backend for this home.
    #[command(
        after_help = "Example: silicon-connect config set connect-backend-url https://your-silicon-connect-backend.example\nSilicon Accounts: silicon-connect config set accounts-backend-url https://backend.accounts.example (sign in again afterwards)\n--connect-backend-url/SILICON_CONNECT_BACKEND_URL and --accounts-backend-url/SILICON_ACCOUNTS_BACKEND_URL override the saved values.\nRelated: silicon-connect config show, silicon-connect config home --help, silicon-connect accounts"
    )]
    Set {
        /// Setting name: connect-backend-url or accounts-backend-url.
        key: String,
        /// URL (https, or http on this machine).
        value: String,
    },
}

#[derive(Debug, Clone, Subcommand)]
pub enum AssetCommand {
    /// List the downloadable files and media embedded in one call's result.
    #[command(
        after_help = "Example: silicon-connect asset ls <call-id>\nNote the zero-based index and media type before saving.\nRelated: silicon-connect activity ls --help, silicon-connect activity show --help, silicon-connect asset get --help"
    )]
    Ls {
        /// A completed call ID (yours, or a Silicon's you look after).
        call: String,
    },
    /// Save one asset to a new private file; existing files are never replaced.
    #[command(
        after_help = "Example: silicon-connect asset get <call-id> 0 --output ./result.bin\nChoose the index and extension from asset ls. The parent directory must exist; --json changes the status output, not the saved bytes.\nRelated: silicon-connect asset ls --help, silicon-connect asset link --help"
    )]
    Get {
        /// A completed call ID, not a connection name.
        call: String,
        /// Zero-based asset index from asset ls.
        index: u32,
        /// New output file; its parent must exist and existing files are never overwritten.
        #[arg(long)]
        output: std::path::PathBuf,
    },
    /// Make a one-time link to one asset that works without signing in, for 60 seconds.
    #[command(
        after_help = "Example: silicon-connect asset link <call-id> 0\nOpen it in a browser or hand it to whoever needs the file. It works once and re-checks your access when used.\nRelated: silicon-connect asset ls --help, silicon-connect asset get --help"
    )]
    Link {
        /// A completed call ID.
        call: String,
        /// Zero-based asset index from asset ls.
        index: u32,
    },
}

#[derive(Debug, Clone, Subcommand)]
pub enum CompletionCommand {
    /// Ask the MCP for suggestions for a prompt or resource-template argument.
    #[command(
        after_help = "Example: silicon-connect completion get notes --input '{\"ref\":{\"type\":\"ref/prompt\",\"name\":\"summarize\"},\"argument\":{\"name\":\"text\",\"value\":\"hel\"}}'\nUse a prompt and argument from prompt ls. For a resource template use ref {\"type\":\"ref/resource\",\"uri\":\"<advertised-uri-template>\"} with its variable name. The MCP must support completions.\nRelated: silicon-connect prompt ls --help, silicon-connect prompt get --help, silicon-connect resource templates --help"
    )]
    Get {
        /// Connection name or ID from connection ls.
        connection: String,
        /// Full MCP completion params object with ref and argument (JSON, @file or -), without a JSON-RPC envelope.
        #[arg(long, allow_hyphen_values = true)]
        input: String,
    },
}

#[derive(Debug, Clone, Copy, ValueEnum)]
pub enum DocsTopic {
    /// Sign-in, connections, provider accounts, sharing and everyday CLI workflows.
    Usage,
    /// Architecture, local development, configuration, testing and release notes.
    #[value(alias = "dev")]
    Development,
}
impl DocsTopic {
    pub fn name(self) -> &'static str {
        match self {
            Self::Usage => "usage",
            Self::Development => "development",
        }
    }
    pub fn content(self) -> &'static str {
        match self {
            Self::Usage => include_str!("../README.md"),
            Self::Development => include_str!("../docs/development.md"),
        }
    }
}
