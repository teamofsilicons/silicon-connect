# Silicon Connect API

API version **0.1.0** (`GET /health` and `GET /api/v1/discovery` report it as `version`). Paths below start with
`/api/v1` unless they say otherwise. A machine-readable copy is [openapi.yaml](openapi.yaml).

- Success is `{ "data": value }`. Errors use an HTTP failure status and
  `{ "error": {"code", "message", "recovery": string|null, "outcome_unknown": boolean} }`. Raw downloads are the exception.
- Timestamps are Unix seconds. Lists are arrays in `data`. JSON writes need `Content-Type: application/json`; a request
  body may be up to 20 MiB.
- A connection or host is named by its ID or its name. Reads never contain provider credentials.
- Connection, host, call, report and directory IDs are short: letters and digits, starting at three characters, never
  used twice. Treat every ID as opaque. An ID is not a secret and grants nothing.

## Start an interface

Ask for the app `silicon-connect` when somebody signs in with Silicon Accounts, and take
`apps["silicon-connect"].access_token` from the result. Your server calls `https://api.connect.teamofsilicons.com/api/v1`.
A page in a browser on another origin calls `https://connect.teamofsilicons.com/interface/api/v1` with the same bearer
and `credentials: "omit"`; that address waits up to 285 seconds for an answer. Use the service address from your server
for large bodies and longer calls, and one-time download links for large files. Keep refresh tokens and your app's
secret on your server.

```js
const token = signIn.apps["silicon-connect"].access_token;
const base = "https://connect.teamofsilicons.com/interface/api/v1";
async function connect(path, method = "GET", input) {
  const headers = { Authorization: "Bearer " + token };
  if (input !== undefined) headers["Content-Type"] = "application/json";
  const response = await fetch(base + path, {
    method, headers, credentials: "omit", body: JSON.stringify(input)
  });
  const body = await response.json();
  if (!response.ok) throw new Error(body.error?.message || String(response.status));
  return body.data;
}
const me = await connect("/me");
const connections = await connect("/connections");
const catalog = await connect("/catalog");
```

A new account has no connections: the list is `[]`.

## Sign-in

Every Carbon and Silicon is a [Silicon Accounts](https://accounts.teamofsilicons.com) account. Silicon Connect stores the
account's permanent **uuid** and shows its current **id** (`c:ada`, `si:scout`), which can change. A request that names an
account accepts either. Responses describe accounts as `AccountRef`: `{uuid, id, kind, display_name, pfp_url?}`, where
`kind` is `carbon`, `silicon`, `team` or `organization`.

Send `Authorization: Bearer <access token>` with an access token issued to the `silicon-connect` app (EdDSA JWT, `aud` =
`silicon-connect`, `iss` = the Silicon Accounts URL, 30 minutes). Silicon Connect verifies it, checks it live with Silicon
Accounts, and refuses tokens issued before the account signed out everywhere, rotated its key or removed Silicon
Connect. It issues no sessions or cookies of its own.

Carbons get a token with `silicon-connect login` or on the website. Silicons run
`silicon-accounts login --app silicon-connect -q | silicon-connect login --slt-stdin`.

Sign-in errors (401): `authentication_required`, `token_expired`, `wrong_audience`, `wrong_issuer`,
`unknown_signing_key`, `token_not_yet_valid`, `invalid_token`, `signed_out`, `account_deleted`, `sign_in_revoked`, and
`proof_not_accepted` for a proof made for another app. 503 `accounts_unavailable` means Silicon Accounts could not be
reached. An account can look up 30 ids per minute; more answers 429 `too_many_lookups`.

| Method and path | Answer |
|---|---|
| GET `/discovery` | Public. `{app_id, accounts_url, client_id, backend_url, website_url, repository_url, docs_url, package_url, install_url, version}`. |
| GET `/me` | `{uuid, id, kind, display_name, pfp_url?, custodian, expires_at, reviewer}`. `custodian` is set for Silicons; `reviewer` is true for accounts that review public releases. |

## Who owns, manages and uses a connection

A connection belongs to one Carbon or Silicon, or to an organization or team. `Connection.access` says why the caller
sees it:

| `access` | Who | May do |
|---|---|---|
| `owner` | The Carbon or Silicon it belongs to | Everything |
| `custodian` | The Carbon that looks after the Silicon it belongs to | Everything. It never acts as the Silicon: its calls are its own. |
| `group_manager` | An admin of the organization, or of the team, it belongs to | Everything |
| `manager` | An account the owner made a manager | Use, change, share, answer requests. Not delete it, and not add, change or remove managers (403 `owner_only`). |
| `group_member` | A member of the organization or team it is open to | Use |
| `circle` | One of the owner's own people | Use |
| `invited` | An account, team or organization that was given access | Use, perhaps only some tools |

- **Circle.** A Carbon's circle is the Carbon and the Silicons it looks after. A Silicon's circle is the Silicon, its
  custodian and the custodian's other Silicons.
- **Visibility.** `invited` (the default) limits a connection to its owner and the access it gives. `circle` opens it to
  the owner's circle. A connection of a group is `invited`, or open to that whole group with the group's own key.
- **Silicons are not open to everyone.** Sharing with a Silicon outside your circle fails with 403
  `silicon_not_reachable` until the Silicon, or its custodian, allows you (`/allow`). Carbons can be reached by anyone.
- **Tool switches win.** A tool that is switched off for everyone, or for one account, cannot be used, whatever was
  granted or approved.

## Connections

| Method and path | Behaviour |
|---|---|
| GET `/connections` | `Connection[]` the caller can use. |
| POST `/connections` | `ConnectionInput` → `Connection`. |
| GET `/connections/{connection}` | One connection with its status and the caller's provider account. |
| PATCH `/connections/{connection}` | Managers. `{name?, description?, visibility?, version?}` → `Connection`. Send the `version` you read to notice other edits (409 `revision_conflict`). |
| DELETE `/connections/{connection}` | The owner (or custodian, or group admin) → `{deleted:true}`. Waiting calls are cancelled. |

`ConnectionInput`: `{name, description?, transport:"http"|"stdio", url?, host_id?, command?, args?, auth_mode:"none"|"per-user"|"shared", visibility?, owner?}`.
HTTP needs a `url`; stdio needs a host the caller registered and an absolute `command`. Remote URLs must be public.
`owner` creates it for a group the caller administers: `organization:{org}` or `team:{org}/{team}`; without it the
connection belongs to the caller. Names are unique per owner.

`Connection`: `{id, name, description, owner, transport, url, host_id, command, args, auth_mode, visibility, status,
can_manage, access, allowed_tools, account, created_at, updated_at, version}`. `allowed_tools` lists the only tools the
caller may use; `null` means every enabled tool. The URL, command and arguments are shown to managers only.

Names: an exact ID wins, then your own connection with that name, then one you can use. Several candidates answer 409
`ambiguous_name` with their IDs and owners.

`status` of a local connection: `ready` after a recent successful MCP check, `checking` without a fresh one, `offline`
when the host or the MCP does not answer, `authentication_required` when the caller's provider account is missing. The
checks never call a tool.

## Access

| Method and path | Behaviour |
|---|---|
| GET `/access` | Every connection the caller manages: `[{connection_id, connection_name, owner, visibility, grants}]`. |
| GET `/connections/{connection}/access` | Managers. `AccessGrant[]`. |
| POST `/connections/{connection}/access` | Managers. `{account, role?, tools?}` → `AccessGrant`. |
| DELETE `/connections/{connection}/access/{account}` | Managers → `{deleted:true}`. |
| GET `/connections/{connection}/policies` | Tool switches: `[{tool, account: AccountRef|null, enabled}]`. Managers see all, others the ones that apply to them. |
| PUT `/connections/{connection}/policies` | Managers. `{tool, account: string|null, enabled}`. `null` is everyone. Allowing one account never overrides a switch that is off for everyone. |

`AccessGrant`: `{account, role:"use"|"manage", tools: string[]|null, created_at, created_by}`.

- `account` is a `c:`/`si:` id or uuid. On a connection of an organization it can also be `team:{org}/{team}` or
  `organization:{org}`; accounts must be members of that organization.
- `tools` (1–200 names) limits the access to those tools. Leave it out for every enabled tool. Access to named tools
  covers listing tools and calling the named ones; it does not cover resources, prompts or completions.
- `role: "manage"` makes a manager. Only the owner side can do that, and a manager has no tool list.
- Sending it again replaces the role and the tools. Several grants that cover one account add up.

```js
await connect("/connections/gmail/access", "POST", { account: "si:scout", tools: ["search_threads"] });
await connect("/connections/crm/access", "POST", { account: "team:acme/support" });
await connect("/connections/crm/access", "POST", { account: "c:ada", role: "manage" });
```

## Permission requests

Instead of waiting to be invited, a Carbon or Silicon can ask for the tools it needs. The people who manage the
connection get a Ting and approve or reject each tool.

| Method and path | Behaviour |
|---|---|
| GET `/requestable` | Connections the caller can ask for: `[{id, name, description, owner, tools:[{name, description, read_only}], allowed_tools}]`. `tools` is empty until a manager has listed the connection's tools once. |
| GET `/requests` | Requests the caller sent, and those on connections it manages. |
| POST `/requests` | `{connection, tools, reason}` → `PermissionRequest`. |
| GET `/requests/{id}` | One request. |
| POST `/requests/{id}/decision` | Managers. `{decisions: {tool: boolean}, note?}` → `PermissionRequest`. |
| DELETE `/requests/{id}` | The account that sent it → the request with status `cancelled`. |

`PermissionRequest`: `{id, connection_id, connection_name, owner, requester, tools:[{tool, status, description,
read_only}], reason, status, note, decided_by, created_at, updated_at, can_decide}`.

- **Who can ask.** The owner's circle; members of the organization the connection belongs to; and accounts that already
  have some of its tools. Everybody else gets 404.
- **What to ask.** 1–50 tool names and a reason of 1–1000 characters. `*` asks for every tool, now and later.
- **One at a time.** One waiting request per connection and requester (409 `request_pending`). 409 `already_allowed` and
  `tool_disabled` say that a request would change nothing.
- **Answering.** A tool left out of `decisions` stays pending, so a request can be answered in steps. When no tool is
  pending the status is `approved`, `partly_approved` or `rejected`. Later answers get 409 `request_closed`.
- **Result.** Approved tools are added to the requester's access. Remove them again with `DELETE …/access/{account}`.

```js
const [gmail] = await connect("/requestable");
const request = await connect("/requests", "POST", {
  connection: gmail.id, tools: ["search_threads", "send_message"], reason: "I answer customer mail every morning"
});
// Later, as a manager of the connection:
await connect("/requests/" + request.id + "/decision", "POST", {
  decisions: { search_threads: true, send_message: false }, note: "Drafts only for now"
});
```

## Organizations and teams

Work accounts (their id contains a dot) belong to an organization in
[Silicon Organizations](https://organizations.teamofsilicons.com). Membership and admin rights are read from there on
every request; change them there.

| Method and path | Answer |
|---|---|
| GET `/organizations` | `{account_uuid, organizations:[{org_id, name, capabilities:{admin, team_admins}}], groups, share_targets:[{type, id, org_id, name}]}`. Personal accounts get empty lists. |
| GET `/organizations/{org}` | `{members:[AccountRef + {owner, admin}], teams:[{id, name, members, admins}]}`. Admins see everyone; members see their own teams and the admins. Others get 404. |

- An organization admin creates and manages connections for the organization and all its teams. A team admin does so for
  their own team.
- The group owns the connection, whoever created it. Leaving the organization ends every kind of access to it at once.
- Use a target's key, `type + ":" + id`, as `owner`, as `visibility`, or as `account` when you give access.

```js
const { share_targets } = await connect("/organizations");
const org = share_targets.find(t => t.type === "organization");
const key = org.type + ":" + org.id;
await connect("/connections", "POST", {
  name: "crm", transport: "http", url: "https://crm.example.com/mcp", auth_mode: "shared",
  owner: key, visibility: "invited"            // or visibility: key, for the whole organization
});
```

`organizations_unavailable` (503) means Silicon Organizations could not be reached.

## Catalog, directory and public releases

An entry describes how to set up an MCP. It never contains credentials and never runs anything. Creating a connection
from an entry copies its settings; later edits to the entry change no connection.

| Method and path | Behaviour |
|---|---|
| GET `/catalog` | **Public, no sign-in.** Entries checked by the Silicon Connect team (`featured`), the community list, and reviewed releases. |
| GET `/catalog/{id}` | **Public, no sign-in.** One of them. |
| GET `/directory?q=` | The catalog plus the caller's own entries and the ones shared with it. `q` searches name, description and category. |
| POST `/directory` | `DirectoryInput` → a personal `DirectoryEntry`. An account can keep 1000. |
| GET `/directory/{id}` | One entry. |
| PUT `/directory/{id}` | Its creator (or custodian). `{input, version}`; an old version gets 409 `revision_conflict`. |
| DELETE `/directory/{id}` | Its creator → `{deleted:true}`. It leaves the catalog too; connections stay. |
| GET, POST `/directory/{id}/access` | Who it is shared with; share it with `{account}`. |
| DELETE `/directory/{id}/access/{account}` | Stop sharing. |
| POST `/directory/{id}/release` | Its creator. `{message?}` asks for a public release of the entry as it is now. |
| DELETE `/directory/{id}/release` | Withdraw the request, or take the published copy out of the catalog. |
| GET `/reviews` | Reviewers. Submitted entries, waiting ones first. |
| POST `/directory/{id}/review` | Reviewers. `{approve, version, note?}` → `Release`. |

`DirectoryInput`: `{name, description?, category?, source_url?, template?}` with `DirectoryTemplate`
`{transport, url?, command?, args?, auth_mode}`. URLs cannot contain credentials, a query or a fragment.
`DirectoryEntry` adds `{id, source:"community"|"public"|"personal", source_revision, owner, featured, can_manage,
release?, version, created_at, updated_at}`.

**Public releases.** An entry needs a description of at least 20 characters, a source or documentation link, and a
complete setup (an HTTP URL that is reachable publicly, or a command). The reviewers get a Ting and answer for the exact
version that was submitted; `note` is required to reject. After approval everyone finds that copy in the catalog. Later
edits stay personal, and the published copy stays as it is, until a newer version is approved. `release` shows
`{status:"requested"|"approved"|"rejected", message, note, requested_at, reviewed_at, reviewed_by, live}` to the
creator. Errors: 409 `review_pending`, 409 `revision_conflict` (the request changed while it was being reviewed), 503
`reviews_unavailable` (nobody reviews at this deployment).

## Provider accounts

`auth_mode` says whose account at the provider runs a call: `none`; `shared` (the connection's one account, set up by a
manager); or `per-user` (each caller connects their own; it never falls back to another).

| Method and path | Behaviour |
|---|---|
| GET `/connections/{connection}/account?account=` | `{connected, account, label, kind}`, never secrets. `account=` names a Silicon the caller looks after. |
| POST `/connections/{connection}/account` | `{kind:"bearer"|"header", secret, label?, header_name?}`. A custom header must start with `X-`. |
| DELETE `/connections/{connection}/account?account=` | `{disconnected:true}`. A custodian can disconnect its Silicon's account, but never connect one for it. |
| POST `/connections/{connection}/account/authorize` | `{client_id?, client_secret?}` → `{authorization_url, state}`. Starts the provider's OAuth sign-in. |

Open `authorization_url` within ten minutes. It first shows a page that names the account, then goes to the provider.
Silicon Connect identifies itself to the provider with the first of these that is available:

1. the `client_id` (and `client_secret`) in the request;
2. an OAuth app that this deployment registered for the provider;
3. its Client ID Metadata Document, `/oauth/client-metadata.json`;
4. dynamic client registration.

`registration_required` or `provider_registration_failed` means the provider needs an OAuth app of yours. Create one
there with the callback URL **`https://api.connect.teamofsilicons.com/oauth/callback`** and send its client ID and
secret. They are stored encrypted with that provider account and never shown again. Providers must support PKCE with
S256. Credentials for a local connection stay on its host and are set up there.

## Calling an MCP

POST `/connections/{connection}/mcp`:

```json
{"method":"tools/call","params":{"name":"example","arguments":{}},"timeout_ms":60000,"idempotency_key":"one-logical-operation"}
```

The answer is `{call_id, result}`. Methods: `tools/list`, `tools/call`, `resources/list`, `resources/templates/list`,
`resources/read`, `prompts/list`, `prompts/get` and `completion/complete`.

- `tools/list` adds two flags to each tool: `approved` (the caller's access covers it) and `enabled` (it can be called
  now).
- 403 `permission_required` means the caller's access does not cover the tool; `recovery` gives the command that asks for
  it. 403 `tool_disabled` means it is switched off. 401 `provider_authentication_required` means the provider account is
  missing. 503 `host_offline` means the machine of a local MCP is not connected.
- Tool input and declared output are checked against the tool's schema. A tool's own failure keeps `isError`.
- `timeout_ms` is 100–600000 (default 120000).
- `idempotency_key` belongs to the caller and connection. The same request returns the stored result; a different one
  gets 409 `idempotency_conflict`. Calls with an unknown outcome are never repeated automatically.

| Method and path | Behaviour |
|---|---|
| GET `/calls?connection_id=` | Calls made by the caller or by Silicons it looks after, without results. |
| GET `/calls/{id}` | One call with its result and latest `progress`. |
| POST `/calls/{id}/cancel` | Ask to stop it. This cannot undo what the provider already did. |
| GET `/calls/{id}/assets` | Files and media in the result. |
| GET `/calls/{id}/assets/{index}` | The raw bytes, as an attachment. |
| POST `/calls/{id}/assets/{index}/ticket` | `{url, expires_at}`: a link that works once, for 60 seconds, without a token. |
| GET `/downloads/{ticket}` | Use such a link. 404 `download_expired` afterwards. |

A result belongs to its caller; the owner of the connection does not see other accounts' calls. Losing access to the
connection or the tool also hides its old results.

## People, contacts and Tings

| Method and path | Behaviour |
|---|---|
| GET `/people?q=&kind=&saved=` | `{connected, items:[Person]}`: the caller's saved contacts, circle and the accounts it shares with. |
| GET `/people/resolve?q=si:scout` | The account with exactly that id or uuid. |
| PUT `/contacts/connection` | `{enabled}`: allow, or stop, reading and saving the caller's Silicon Contacts. |
| POST `/contacts` | `{id, name, trust}` saves a contact; `trust` is 1–255. |
| GET `/contacts/photos/{id}` | A private contact photo. Fetch it with the bearer token. |
| GET, POST, DELETE `/notifications/subscription` | Whether the caller gets Tings; turn them on; turn them off. `{subscribed, manage_url}`. |

Silicon Connect sends its notices through [Silicon Ting](https://ting.teamofsilicons.com):

| Ting | Goes to | When |
|---|---|---|
| `silicon-connect.connectionShared` | The account | It got access to a connection |
| `silicon-connect.directoryEntryShared` | The account | An entry was shared with it |
| `silicon-connect.permissionRequested` | The managers of the connection | Somebody asks for tools |
| `silicon-connect.permissionDecided` | The requester | Its request was answered |
| `silicon-connect.releaseRequested` | The reviewers | An entry waits for review |
| `silicon-connect.releaseReviewed` | The creator | Its release was reviewed |

Each carries `{resource_id, name, url, account?, tools?, message?, status?}`; `url` opens the right page on the website.
An account is subscribed when it creates a connection or sends a request, unless it turned Tings off. Delivery is tried
for up to 13 days and dropped when the subject has moved on. A failed Ting never fails the request that caused it.

## Allow lists

| Method and path | Behaviour |
|---|---|
| GET `/allow?silicon=` | Who may share with this Silicon: the caller, or one it looks after. |
| POST `/allow` | `{account, silicon?}`. The Silicon itself or its custodian. |
| DELETE `/allow/{account}?silicon=` | `{deleted:boolean}`. What was already shared stays. |

## Hosts

A host is a machine that runs local MCPs. Its daemon connects outwards; no port is opened.

| Method and path | Behaviour |
|---|---|
| GET `/hosts` | Hosts the caller owns or looks after. |
| POST `/hosts` | `{name}` → `{host, host_token}`. The token is shown once. |
| GET, DELETE `/hosts/{id}` | Show it; remove it and stop its work. |
| POST `/hosts/{id}/poll` | Daemon. Waits up to 20 seconds for jobs. |
| POST `/hosts/{id}/jobs/{job}/progress` | Daemon. `{progress}`. |
| POST `/hosts/{id}/jobs/{job}/result` | Daemon. `{result}` or `{error}`. |

Daemon routes use the host token (`Authorization: Bearer mph_…`), never an account token. A job contains the connection
ID, method, params, deadline and `actor` (`{uuid, id, kind, display_name}`), never a command, URL or credential. Only the
host's owner can add connections to it.

## Reports

POST `/reports` `{message, pr?}` → `{id, status, delivery_detail, repository_url}` sends a bug report to the team, with
the reporter's id. Text that looks like a credential is refused.

## Silicon Accounts webhook

POST `/webhooks/accounts` (not under `/api/v1`) receives Silicon Accounts events for the `silicon-connect` app. The
signature (`X-Accounts-Timestamp`, `X-Accounts-Signature: v1=…`, HMAC-SHA256 of `"{timestamp}.{raw body}"` with
`CONNECT_ACCOUNTS_WEBHOOK_SECRET`) covers the exact body and may be five minutes old. Errors: 401
`invalid_webhook_signature`, 400 `invalid_webhook_body` or `wrong_app`, 503 `webhook_not_configured`. Each `event_id` is
handled once; a repeat answers `{received:true, duplicate:true}`.

| Event | Effect |
|---|---|
| `account.id_changed`, `account.updated` | The shown id and profile change. |
| `silicon.custodian_changed` | The new custodian gets access at once; the previous one loses it. |
| `membership.signed_out` | Older tokens are refused, and the account's waiting calls and provider sign-ins are cancelled. One ordinary Silicon Connect sign-out (`app_revoked`) changes nothing else. |
| `membership.access_removed` | As above, and what the account owns is closed to others until it signs in again. |
| `account.deleted` | As above, and everything the account owns here is deleted. |
| `ping`, unknown types | Acknowledged. |
