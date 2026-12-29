//! Public, serializable Silicon Connect API contracts. No storage or runtime side effects.
//!
//! Identity: every Carbon and Silicon is a Silicon Accounts account. Silicon Connect keys
//! everything on the account's permanent `uuid` (short, case-sensitive) and only
//! displays its current public id (`c:ada`, `si:scout`), which can change.
pub mod endpoints;

use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;

/// A Carbon or Silicon as Silicon Connect shows it.
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct AccountRef {
    /// Permanent Silicon Accounts uuid. Key on this, never on `id`.
    pub uuid: String,
    /// Current public id (`c:…` or `si:…`). Empty when Silicon Connect does not know it.
    #[serde(default)]
    pub id: String,
    /// `carbon` or `silicon`; empty when unknown.
    #[serde(default)]
    pub kind: String,
    #[serde(default)]
    pub display_name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pfp_url: Option<String>,
}

/// The signed-in Carbon or Silicon (`GET /api/v1/me`).
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct Me {
    #[serde(flatten)]
    pub account: AccountRef,
    /// A Silicon's custodian. Always `None` for Carbons.
    #[serde(default)]
    pub custodian: Option<AccountRef>,
    /// The access token's expiry (Unix seconds).
    #[serde(default)]
    pub expires_at: i64,
    /// The account runs Silicon Connect: provider keys, services and release reviews.
    #[serde(default)]
    pub admin: bool,
}

/// Public service discovery (`GET /api/v1/discovery`). Needs no sign-in.
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct Discovery {
    pub app_id: String,
    /// The issuer of Silicon Accounts' tokens. Empty while the service cannot read it.
    pub accounts_url: String,
    /// The OAuth client id public clients (the CLI) use: the app id.
    pub client_id: String,
    pub backend_url: String,
    /// The return address that an OAuth app of your own at a provider needs.
    #[serde(default)]
    pub callback_url: String,
    pub website_url: String,
    pub repository_url: String,
    pub docs_url: String,
    /// The Rust package (`silicon-connect-client`, in this repository).
    pub package_url: String,
    /// The `silicon-connect` listing on Silicon Apps (`silicon-apps install silicon-connect`).
    pub install_url: String,
    /// Silicon Connect API contract version.
    pub version: String,
}

/// The account a host job runs for. `uuid` keys its own provider account on the host.
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct Actor {
    #[serde(default)]
    pub uuid: String,
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub kind: String,
    #[serde(default)]
    pub display_name: String,
}

/// A configured MCP and who may use it.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Connection {
    pub id: String,
    pub name: String,
    pub description: String,
    /// The Carbon or Silicon that created it.
    #[serde(default)]
    pub owner: AccountRef,
    pub transport: String,
    pub url: Option<String>,
    pub host_id: Option<String>,
    pub command: Option<String>,
    #[serde(default)]
    pub args: Vec<String>,
    pub auth_mode: String,
    /// `invited`: the owner and accounts it adds. `circle`: also the owner's
    /// circle (a Carbon and the Silicons it looks after, or a Silicon, its
    /// custodian and the custodian's other Silicons).
    pub visibility: String,
    pub status: String,
    pub can_manage: bool,
    /// Why the caller can see it: `owner`, `custodian` (the owner is a Silicon
    /// the caller looks after), `circle`, `invited`, `manager` (made a manager by
    /// the owner), `group_member` or `group_manager`.
    #[serde(default)]
    pub access: String,
    /// The tools the caller was approved for; `None` means every enabled tool.
    #[serde(default)]
    pub allowed_tools: Option<Vec<String>>,
    pub account: Option<AccountStatus>,
    /// The service it connects (`gmail`), when it is one Silicon Connect offers.
    #[serde(default)]
    pub service: Option<String>,
    #[serde(default)]
    pub service_name: Option<String>,
    /// That service's permissions, to give and ask for instead of single tools.
    #[serde(default)]
    pub permissions: Vec<Permission>,
    pub created_at: i64,
    pub updated_at: i64,
    pub version: i64,
}

/// One permission of a service in plain words. Give or ask for it as the tool name
/// `group:{id}`; it always covers the tools the service lists for it now.
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct Permission {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub tools: Vec<String>,
    /// The least access its tools need at the provider.
    #[serde(default)]
    pub scopes: Vec<String>,
}

/// A service people connect by name (`GET /api/v1/services`).
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Service {
    pub slug: String,
    pub name: String,
    pub description: String,
    pub category: String,
    #[serde(default)]
    pub source_url: Option<String>,
    /// It can be connected now. Otherwise ask for it and get a Ting when it can.
    pub ready: bool,
    /// Its official server exists, so it can be connected with an OAuth app of your own.
    #[serde(default)]
    pub own_app: bool,
    /// Every customer has their own server: what its address looks like, with `*` for
    /// their part. Connect it with that `url` and an OAuth app of your own there.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub address: Option<String>,
    /// How to get that address and OAuth app.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub steps: Vec<String>,
    #[serde(default)]
    pub permissions: Vec<Permission>,
    /// The caller waits for it.
    #[serde(default)]
    pub requested: bool,
}

/// `POST /api/v1/services/{service}/connect`.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ServiceConnectInput {
    /// Connect one more account of a service you already connected.
    #[serde(default)]
    pub another: bool,
    /// `organization:{org}` or `team:{org}/{team}` to connect it for a group you
    /// administer. Only its members can use it. Default: you.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub owner: Option<String>,
    /// Your own server, for a service with an `address`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    /// Your own OAuth app at the provider, instead of Silicon Connect's.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub client_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub client_secret: Option<String>,
}

/// The connection, and the page where its owner signs in with the provider
/// (`None`: nothing to sign in to).
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct ServiceConnected {
    pub connection: Connection,
    #[serde(default)]
    pub authorization_url: Option<String>,
}

/// `GET /api/v1/services/{service}/status?from=c:ada`: what a Silicon may do with
/// somebody's service.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct ServiceStatus {
    pub service: String,
    pub from: AccountRef,
    /// They connected it.
    pub connected: bool,
    /// The connection to call, once the caller may use some of it.
    #[serde(default)]
    pub connection_id: Option<String>,
    /// The tools the caller may use; `None` with a `connection_id` means every one.
    #[serde(default)]
    pub allowed_tools: Option<Vec<String>>,
    /// The caller's request that still waits for an answer.
    #[serde(default)]
    pub request_id: Option<String>,
}

/// `POST /api/v1/service-requests`: ask for a service that is not ready yet, by its
/// `service` slug, or by `name` when Silicon Connect does not list it.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ServiceRequestInput {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub service: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(default)]
    pub note: String,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ConnectionInput {
    pub name: String,
    #[serde(default)]
    pub description: String,
    pub transport: String,
    pub url: Option<String>,
    pub host_id: Option<String>,
    pub command: Option<String>,
    #[serde(default)]
    pub args: Vec<String>,
    pub auth_mode: String,
    /// `invited` (default), `circle`, or `organization:{org}` / `team:{org}/{team}`
    /// to give a whole organization or team its use.
    #[serde(default)]
    pub visibility: String,
    /// `organization:{org}` or `team:{org}/{team}` to create it for an organization
    /// or team. Default: the caller, or the group named by `visibility`.
    #[serde(default)]
    pub owner: Option<String>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ConnectionUpdate {
    pub name: Option<String>,
    pub description: Option<String>,
    pub visibility: Option<String>,
    pub version: Option<i64>,
}

/// Whose provider account a connection uses for the caller. Never contains secrets.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct AccountStatus {
    pub connected: bool,
    /// The account whose provider credentials run calls: the owner for shared
    /// connections, the caller (or the account asked about) for per-user ones.
    /// `None` for connections without provider authentication.
    #[serde(default)]
    pub account: Option<AccountRef>,
    /// Who signed it in. It is theirs: they can always disconnect it, and it goes with
    /// their account.
    #[serde(default)]
    pub connected_by: Option<AccountRef>,
    pub label: String,
    pub kind: String,
    /// The owner entered an OAuth app of their own for signing in.
    #[serde(default)]
    pub own_app: bool,
    /// The saved sign-in stopped working: nothing runs until somebody signs in again.
    /// `connected` stays true, because it is still saved.
    #[serde(default)]
    pub sign_in_again: bool,
}

/// Permission on a connection, given to an account, a team or an organization
/// (`account.kind` is `carbon`, `silicon`, `team` or `organization`).
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct AccessGrant {
    pub account: AccountRef,
    /// `use`, or `manage` to also change the connection and who may use it.
    #[serde(default)]
    pub role: String,
    /// The only tools it covers; `None` covers every enabled tool.
    #[serde(default)]
    pub tools: Option<Vec<String>>,
    pub created_at: i64,
    /// Who added it; `None` when that was not recorded.
    #[serde(default)]
    pub created_by: Option<AccountRef>,
}

/// `POST …/access`: who to add (`c:`/`si:` id, uuid, `team:{org}/{team}` or
/// `organization:{org}`) and what they may do. Sending it again replaces both.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AccessInput {
    pub account: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub role: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tools: Option<Vec<String>>,
}

/// One tool as its MCP described it when a manager last listed the tools.
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct ToolSummary {
    pub name: String,
    #[serde(default)]
    pub description: String,
    /// The MCP says the tool only reads. A hint from the provider, not a guarantee.
    #[serde(default)]
    pub read_only: Option<bool>,
}

/// A connection the caller can ask permission for (`GET /api/v1/requestable`).
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Requestable {
    pub id: String,
    pub name: String,
    pub description: String,
    pub owner: AccountRef,
    /// Empty until a manager has listed the connection's tools once.
    pub tools: Vec<ToolSummary>,
    /// Already allowed; `None` means every enabled tool.
    pub allowed_tools: Option<Vec<String>>,
}

/// `POST /api/v1/requests`: ask somebody for their `service`, or for tools of a
/// `connection` you can find. The tool `*` asks for all.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RequestInput {
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub connection: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tools: Vec<String>,
    pub reason: String,
    /// The service's slug (`gmail`). They may connect it when they answer.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub service: Option<String>,
    /// Whose service: a `c:`/`si:` id or uuid. Default: the Silicon's custodian.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from: Option<String>,
    /// Permission ids of the service. Default: all of them.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub permissions: Vec<String>,
}

/// One permission in a request. `status`: `pending`, `approved` or `rejected`.
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct RequestedTool {
    /// A tool's name, `group:{id}` for a service's permission, or `*` for every tool.
    pub tool: String,
    /// The permission's name in plain words; empty for a single tool.
    #[serde(default)]
    pub name: String,
    pub status: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub read_only: Option<bool>,
}

/// `status`: `pending`, `approved`, `partly_approved`, `rejected` or `cancelled`.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct PermissionRequest {
    pub id: String,
    /// The page to send to whoever answers it.
    #[serde(default)]
    pub url: String,
    /// The service it asks for. `connection_id` stays empty until it is approved.
    #[serde(default)]
    pub service: Option<String>,
    pub connection_id: String,
    pub connection_name: String,
    pub owner: AccountRef,
    pub requester: AccountRef,
    pub tools: Vec<RequestedTool>,
    pub reason: String,
    pub status: String,
    #[serde(default)]
    pub note: String,
    #[serde(default)]
    pub decided_by: Option<AccountRef>,
    pub created_at: i64,
    pub updated_at: i64,
    /// The caller may approve or reject it.
    #[serde(default)]
    pub can_decide: bool,
}

/// `POST /api/v1/requests/{id}/decision`: approve (`true`) or reject (`false`) each
/// named tool. Tools left out stay pending.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DecisionInput {
    pub decisions: BTreeMap<String, bool>,
    #[serde(default)]
    pub note: String,
    /// For a service: which of your connections of it to use. Default: the first one
    /// that is signed in.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub connection: Option<String>,
    /// Refuse further requests of this account, until you give it access yourself.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub block: bool,
}

/// Who may use one connection the caller manages (`GET /api/v1/access`).
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct ConnectionAccess {
    pub connection_id: String,
    pub connection_name: String,
    pub owner: AccountRef,
    pub visibility: String,
    pub grants: Vec<AccessGrant>,
}

/// A tool switch for a whole connection (`account` is `None`) or one account.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct ToolPolicy {
    pub tool: String,
    #[serde(default)]
    pub account: Option<AccountRef>,
    pub enabled: bool,
}

/// `PUT …/policies`: `account` is a `c:`/`si:` id or uuid, or `null` for everyone.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ToolPolicyInput {
    pub tool: String,
    #[serde(default)]
    pub account: Option<String>,
    pub enabled: bool,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Host {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub owner: AccountRef,
    pub online: bool,
    pub last_seen: Option<i64>,
    pub created_at: i64,
    /// The caller owns it, or looks after the Silicon that does (list, show, delete).
    #[serde(default)]
    pub can_manage: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct HostRegistration {
    pub host: Host,
    pub host_token: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct RpcInput {
    pub method: String,
    #[serde(default)]
    pub params: Value,
    pub timeout_ms: Option<u64>,
    pub idempotency_key: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct RpcOutput {
    pub call_id: String,
    pub result: Value,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct HostJob {
    pub id: String,
    pub connection_id: String,
    pub method: String,
    pub params: Value,
    pub timeout_ms: u64,
    pub expires_at: i64,
    pub actor: Actor,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct HostPoll {
    #[serde(default)]
    pub registered_connections: Vec<String>,
    #[serde(default)]
    pub capabilities: BTreeMap<String, Value>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct HostPollResult {
    pub jobs: Vec<HostJob>,
    pub cancelled: Vec<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct HostJobResult {
    pub result: Option<Value>,
    pub error: Option<ApiError>,
}

/// One MCP request made through a connection.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Invocation {
    pub id: String,
    pub connection_id: String,
    pub connection_name: String,
    /// The Carbon or Silicon that made the call.
    #[serde(default)]
    pub caller: AccountRef,
    /// Whose provider account ran it; `None` without provider authentication.
    #[serde(default)]
    pub execution_account: Option<AccountRef>,
    pub method: String,
    pub tool_name: Option<String>,
    pub status: String,
    pub created_at: i64,
    pub completed_at: Option<i64>,
    pub result: Option<Value>,
    /// The call finished with a result that has since been erased.
    #[serde(default)]
    pub result_expired: bool,
    pub error: Option<ApiError>,
}

/// Silicon Connect's error body: `{"error":{"code","message","recovery","outcome_unknown"}}`.
/// `recovery` says what to do next; bodies that name it `hint` (the Silicon Accounts
/// style) are read the same way.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ApiError {
    pub code: String,
    pub message: String,
    #[serde(default, alias = "hint")]
    pub recovery: Option<String>,
    #[serde(default)]
    pub outcome_unknown: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Envelope<T> {
    pub data: T,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ErrorEnvelope {
    pub error: ApiError,
}

/// Downloadable content already returned by an invocation. The URL carries no
/// credentials: request it with the same account's access token, or ask for a
/// one-time download ticket.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ResultAsset {
    pub index: u32,
    pub name: String,
    pub mime_type: String,
    pub size: u64,
    pub source_uri: Option<String>,
    pub download_url: String,
}

/// A one-time, short-lived link for one result asset (no credentials needed).
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct DownloadTicket {
    /// Absolute URL; works once, until `expires_at`.
    pub url: String,
    pub expires_at: i64,
}

/// An account allowed to share with a Silicon from outside its circle.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Allowance {
    /// The Silicon whose allow list this is.
    pub silicon: AccountRef,
    /// The account it accepts shares from.
    pub account: AccountRef,
    pub created_at: i64,
    #[serde(default)]
    pub created_by: Option<AccountRef>,
}

/// `POST /api/v1/allow`: allow `account` (`c:`/`si:` id or uuid) to share with
/// `silicon` (default: the caller, which must be a Silicon).
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AllowanceInput {
    pub account: String,
    #[serde(default)]
    pub silicon: Option<String>,
}

/// Public discovery metadata. Templates never contain credentials or execute on selection.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct DirectoryTemplate {
    pub transport: String,
    pub url: Option<String>,
    pub command: Option<String>,
    #[serde(default)]
    pub args: Vec<String>,
    pub auth_mode: String,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct DirectoryInput {
    pub name: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub category: String,
    pub source_url: Option<String>,
    pub template: Option<DirectoryTemplate>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DirectoryUpdate {
    pub input: DirectoryInput,
    pub version: i64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct DirectoryEntry {
    pub id: String,
    pub name: String,
    pub description: String,
    pub category: String,
    /// `community` (the bundled public catalog), `public` (a reviewed release) or
    /// `personal`.
    pub source: String,
    pub source_url: Option<String>,
    pub source_revision: Option<String>,
    /// The creator of a personal entry; `None` for community entries.
    #[serde(default)]
    pub owner: Option<AccountRef>,
    pub can_manage: bool,
    pub template: Option<DirectoryTemplate>,
    /// Checked by the Silicon Connect team and listed first.
    #[serde(default)]
    pub featured: bool,
    /// The public release of a personal entry, shown to its managers and reviewers.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub release: Option<Release>,
    pub version: i64,
    pub created_at: i64,
    pub updated_at: i64,
}

/// Where a personal entry stands on its way to the public catalog.
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct Release {
    /// `requested`, `approved` or `rejected`.
    pub status: String,
    /// What the creator told the reviewers.
    #[serde(default)]
    pub message: String,
    /// What the reviewer answered.
    #[serde(default)]
    pub note: String,
    pub requested_at: i64,
    #[serde(default)]
    pub reviewed_at: Option<i64>,
    #[serde(default)]
    pub reviewed_by: Option<AccountRef>,
    /// A reviewed copy is in the public catalog now. It stays there, unchanged,
    /// while a newer request waits.
    #[serde(default)]
    pub live: bool,
}

/// `POST /api/v1/directory/{entry}/release`: ask for a public release.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReleaseInput {
    #[serde(default)]
    pub message: String,
}

/// `POST /api/v1/directory/{entry}/review`: a reviewer's answer for the exact
/// `version` it looked at.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReviewInput {
    pub approve: bool,
    pub version: i64,
    #[serde(default)]
    pub note: String,
}
