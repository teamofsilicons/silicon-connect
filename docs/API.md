# Silicon Connect API

API version **0.4.0** (`GET /v1/discovery` reports it as `version`). Paths below start with
`/v1` unless they say otherwise. A machine-readable copy is [openapi.yaml](openapi.yaml).
The addresses here belong to 0.3.0 and later. The address that versions up to 0.2.0 of the command and the Rust client
use no longer answers, so update them.

- Success is `{ "data": value }`. Errors use an HTTP failure status and
  `{ "error": {"code", "message", "hint": string|null, "outcome_unknown": boolean} }`. Raw downloads are the exception.
- Timestamps are Unix seconds. Lists are arrays in `data`. JSON writes need `Content-Type: application/json`; a request
  body may be up to 20 MiB.
- `hint` says what to do next. A stored call's own `error` names it `recovery`.
- `GET /v1/connections` answers all of them, or with `?limit=50` a page, newest first. `next_cursor` beside `data` is the
  `cursor` of the next page, and missing on the last.
- `/api/v1` is the older name of `/v1`, for programs up to 0.3.0. There `hint` is `recovery`.
- A connection or host is named by its ID or its name. Reads never contain provider credentials.
- Connection, host, call, report and directory IDs are short: letters and digits, starting at three characters, never
  used twice. Treat every ID as opaque. An ID is not a secret and grants nothing.

## Start an interface

Ask for the app `silicon-connect` when somebody signs in with Silicon Accounts, and take
`apps["silicon-connect"].access_token` from the result. Your server calls `https://backend.connect.teamofsilicons.com/v1`.
A page in a browser on another origin calls the same address with the same bearer and `credentials: "omit"`; the API
takes no cookies. Use one-time download links for large files. Keep refresh tokens and your app's secret on your server.

```js
const token = signIn.apps["silicon-connect"].access_token;
const base = "https://backend.connect.teamofsilicons.com/v1";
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
| GET `/discovery` | Public. `{app_id, accounts_url, client_id, backend_url, callback_url, website_url, repository_url, docs_url, package_url, install_url, version}`. |
| GET `/me` | `{uuid, id, kind, display_name, pfp_url?, custodian, expires_at, admin}`. `custodian` is set for Silicons; `admin` is true for the accounts that run this deployment. |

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

## Services

A service is something people connect by name, such as `gmail`. Silicon Connect knows its official MCP server, how to sign
in to it, and its **permissions**: groups of tools in plain words, such as Read, Draft and Send.

| Method and path | Behaviour |
|---|---|
| GET `/services` | **Public, no sign-in.** `Service[]`. With a token, `requested` says what the caller waits for. |
| GET `/services/{service}` | **Public, no sign-in.** One service. |
| GET `/services/{service}/status?from=` | Whether an account connected it and what the caller may do with it: `{service, from, connected, connection_id, allowed_tools, request_id}`. `from` defaults to a Silicon's custodian. |
| POST `/services/{service}/connect` | `{another?, owner?, url?, client_id?, client_secret?}` → `{connection, authorization_url}`. Open `authorization_url` to sign in; it is `null` when the service is connected already and its sign-in works. If the sign-in stopped working, the same connection signs in again. |
| POST `/service-requests` | `{service}` or `{name}`, and `note?` → `Service`. Wait for a service that is not ready or not listed. A Ting tells you when it is. |
| DELETE `/service-requests/{service}` | Stop waiting. |

`Service`: `{slug, name, description, category, source_url, ready, own_app, address?, steps?, permissions:[{id, name,
description, tools, scopes}], requested}`.

- `ready: false` answers `connect` with 409 `service_not_ready`, unless you send the `client_id` (and `client_secret`) of
  an OAuth app of your own and `own_app` is true.
- `address` is there when every customer has their own server at the provider, as with Salesforce: it is what that
  address looks like, with `*` for your part, and `steps` say how to get it and the keys. Send yours as `url` with your
  `client_id` and `client_secret`; without them `connect` answers 400 `own_server_needed`.
- `another: true` connects one more account. `owner` connects it for an organization or team, whose members alone can
  use it.
- **Permissions as tools.** Wherever a list of tools gives access, `group:{id}` stands for a permission: `{"account":
  "si:scout", "tools": ["group:read"]}`. It always covers the tools that the service lists for it now. Tools that belong
  to no permission are together in `group:other`. A tool can be in several permissions.
- Any signed-in account can check any account's `status`. It says whether the service is connected; everything else stays
  hidden until access is given.

**Admins** (the accounts in `CONNECT_ADMINS`; everybody else gets 403):

| Method and path | Behaviour |
|---|---|
| GET `/admin` | Every service with who waits for it, whether it has its OAuth app, and the tools its connections really have; the OAuth apps, without their secrets. |
| PUT `/admin/apps` | `{issuer, client_id, client_secret?}`. One app covers every service that signs in at that issuer. |
| DELETE `/admin/apps` | `?issuer=`. |
| PUT `/admin/services/{service}` | Add or change a service and its permissions, for everybody who has them. |
| POST `/admin/services/{service}/answer` | `{add, note?}` opens or closes it. Everybody who waited gets a Ting. |

An OAuth app is used only for a connection to the exact address of a service that names its issuer. A `*` in a service's
address stands for the customer's part; such a service uses only the customers' own OAuth apps.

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
can_manage, access, allowed_tools, account, service, service_name, permissions, created_at, updated_at, version}`.
`service` and `permissions` are set for a connection of a service. `allowed_tools` lists the only tools the
caller may use; `null` means every enabled tool. The URL, command and arguments are shown to managers only.

Names: an exact ID wins, then your own connection with that name, then one you can use. Several candidates answer 409
`ambiguous_name` with their IDs and owners.

`status` is `authentication_required` when the provider account that runs the caller's calls is missing or its sign-in
stopped working (`account.sign_in_again`), and `ready` otherwise. For a local connection `ready` needs a recent successful
MCP check; without a fresh one it is `checking`, and `offline` when the host or the MCP does not answer. The checks never
call a tool.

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

Instead of waiting to be invited, a Carbon or Silicon can ask. It asks a person for a **service**, whether or not they
connected it yet, or it asks for tools of one **connection** that it can find. Whoever decides gets a Ting.

| Method and path | Behaviour |
|---|---|
| GET `/requestable` | Connections the caller can ask for: `[{id, name, description, owner, tools:[{name, description, read_only}], allowed_tools}]`. `tools` is empty until a manager has listed the connection's tools once. |
| GET `/requests` | Requests the caller sent, and those it can answer. |
| POST `/requests` | `{service, from?, permissions?, reason}` or `{connection, tools, reason}` → `PermissionRequest`. |
| GET `/requests/{id}` | One request. |
| POST `/requests/{id}/decision` | `{decisions: {tool: boolean}, note?, connection?, block?}` → `PermissionRequest`. |
| DELETE `/requests/{id}` | The account that sent it → the request with status `cancelled`. |

`PermissionRequest`: `{id, url, service, connection_id, connection_name, owner, requester, tools:[{tool, name, status,
description, read_only}], reason, status, note, decided_by, created_at, updated_at, can_decide}`.

**For a service**

- **Any Silicon can ask any Carbon or Silicon**, also outside its own circle. `from` is whose service it is (default: the
  Silicon's custodian); a custodian answers for its Silicon. Carbons can ask too.
- `permissions` are the service's permission ids; leave them out for all of them. The request then has the tools
  `group:read` and so on, and those are the keys of `decisions`.
- Send `url` to the person. On that page they connect the service if they have not, and allow the request. An approval
  without a connected service answers 409 `service_not_connected`. `connection` picks one of several.
- `block: true`, together with a rejection, refuses what that account asks later, until it is given access directly.
- One request per person and service can wait (409 `request_pending`), 20 in all, and 10 a day to the same person.
- A service of an organization stays with its members: it cannot be asked for this way.

**For a connection**

- **Who can ask.** The owner's circle; members of the organization the connection belongs to; and accounts that already
  have some of its tools. Everybody else gets 404.
- **What to ask.** 1–50 tool names and a reason of 1–1000 characters. `*` asks for every tool, now and later.
- **One at a time.** One waiting request per connection and requester (409 `request_pending`). 409 `already_allowed` and
  `tool_disabled` say that a request would change nothing.
- **Answering.** A tool left out of `decisions` stays pending, so a request can be answered in steps. When no tool is
  pending the status is `approved`, `partly_approved` or `rejected`. Later answers get 409 `request_closed`.
- **Result.** Approved tools are added to the requester's access. Remove them again with `DELETE …/access/{account}`.

```js
const request = await connect("/requests", "POST", {
  service: "gmail", from: "c:ada", permissions: ["read", "send"], reason: "I answer customer mail every morning"
});
// Give request.url to Ada. Later, as Ada:
await connect("/requests/" + request.id + "/decision", "POST", {
  decisions: { "group:read": true, "group:send": false }, note: "Drafts only for now"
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
| GET `/reviews` | Admins. Submitted entries, waiting ones first. |
| POST `/directory/{id}/review` | Admins. `{approve, version, note?}` → `Release`. |

`DirectoryInput`: `{name, description?, category?, source_url?, template?}` with `DirectoryTemplate`
`{transport, url?, command?, args?, auth_mode}`. URLs cannot contain credentials, a query or a fragment.
`DirectoryEntry` adds `{id, source:"community"|"public"|"personal", source_revision, owner, featured, can_manage,
release?, version, created_at, updated_at}`.

**Public releases.** An entry needs a description of at least 20 characters, a source or documentation link, and a
complete setup (an HTTP URL that is reachable publicly, or a command). The admins get a Ting and answer for the exact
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
| GET `/connections/{connection}/account?account=` | `{connected, account, connected_by, label, kind, sign_in_again}`, never secrets. `account=` names a Silicon the caller looks after. |
| POST `/connections/{connection}/account` | `{kind:"bearer"|"header", secret, label?, header_name?}`. A custom header must start with `X-`. |
| DELETE `/connections/{connection}/account?account=` | `{disconnected:true}`. Also erases the results of the calls that ran through that account. A custodian can disconnect its Silicon's account, but never connect one for it. |
| POST `/connections/{connection}/account/authorize` | `{client_id?, client_secret?, default_app?}` → `{authorization_url, state}`. Starts the provider's OAuth sign-in. |

`connected` says that an account is saved. `sign_in_again` says that its sign-in stopped working: the provider did not
renew it, it ended and cannot be renewed, or whoever made it left Silicon Connect. Calls then fail with `provider_reconnect_required` until whoever signs in for
this connection does it again with `/account/authorize`. The connection keeps its ID and everybody's access.

A provider sign-in belongs to the person who made it, `connected_by`, also when a whole team works with it. They can
disconnect it at any time, even when they may no longer use the connection, and it is deleted together with their
account. Sign-ins of organizations and teams from before 29 December 2026 have to be made once more.

Open `authorization_url` within ten minutes. It first shows a page that names the account, then goes to the provider.
Silicon Connect identifies itself to the provider with the first of these that is available:

1. the `client_id` (and `client_secret`) in the request, or the one sent before for this account. `default_app: true`
   forgets it;
2. the OAuth app that the admins entered for the provider, for a service that uses it;
3. its Client ID Metadata Document, `/oauth/client-metadata.json`;
4. dynamic client registration.

`registration_required` or `provider_registration_failed` means the provider needs an OAuth app of yours. Create one
there with the callback URL **`https://backend.connect.teamofsilicons.com/oauth/callback`** and send its client ID and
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
- 403 `permission_required` means the caller's access does not cover the tool; `hint` gives the command that asks for
  it. 403 `tool_disabled` means it is switched off. 401 `provider_authentication_required` means the provider account is
  missing. 503 `host_offline` means the machine of a local MCP is not connected.
- Tool input and declared output are checked against the tool's schema. A tool's own failure keeps `isError`.
- `timeout_ms` is 100–600000 (default 120000).
- `idempotency_key` belongs to the caller and connection. The same request returns the stored result; a different one
  gets 409 `idempotency_conflict`, and one whose result was erased 410 `result_expired`. Calls with an unknown outcome
  are never repeated automatically.
- 409 `confirmation_required` means the provider wants a person to confirm first. The tool has not run. The message ends
  with the page for the answer, whose last part is the call's ID. The same call sent again gives the same page. See
  [Confirmations](#confirmations).

| Method and path | Behaviour |
|---|---|
| GET `/calls?connection_id=` | Calls made by the caller or by Silicons it looks after, without results. |
| GET `/calls/{id}` | One call with its result and latest `progress`, or `result_expired: true`. |
| POST `/calls/{id}/cancel` | Ask to stop it. This cannot undo what the provider already did. |
| GET `/calls/{id}/assets` | Files and media in the result. |
| GET `/calls/{id}/assets/{index}` | The raw bytes, as an attachment. |
| POST `/calls/{id}/assets/{index}/ticket` | `{url, expires_at}`: a link that works once, for 60 seconds, without a token. |
| GET `/downloads/{ticket}` | Use such a link. 404 `download_expired` afterwards. |

A result belongs to its caller; the owner of the connection does not see other accounts' calls. Losing access to the
connection or the tool also hides its old results.

The input, progress and result of a call are erased 30 days after it finished, and at once when its connection is deleted
or its provider account is disconnected. The call stays in the list. `result` is then null and `result_expired` true, and
its files answer 410 `result_expired`. A call that failed keeps its `error`.

## Confirmations

A provider can ask before it runs a tool, as Google Workspace does. The call then has the status `awaiting_confirmation`
until the Carbon behind the provider account answers, at most 24 hours. For a connection of a team or organization it is
30 minutes at most. Only Carbons can use these routes; a Silicon gets 403 `carbon_required`, also for its own call.

The answer has to be given on the website. Any other client, such as the CLI or a program with a Carbon's access token,
can read the question but gets 403 `website_required` for an answer, and the call goes on waiting.

| Method and path | Behaviour |
|---|---|
| GET `/confirmations` | Open questions the caller can answer, oldest first. |
| GET `/confirmations/{call}` | One question. It can be read until a day after `expires_at`, without its text once it is closed. |
| POST `/confirmations/{call}` | Website only. `{choice}`: the `value` of one of its `choices`. 409 `confirmation_closed` when it is not open any more. |

A question has `title`, `message` (the provider's text; it may contain Markdown), `arguments` (what the call sends) and
`choices` (`{value, label, effect}`). `effect` is `no`, `once` or `always`; the provider remembers `always` and asks no
more. `google` says that the provider is Google.

After a yes the call goes on by itself: `running`, then its result under GET `/calls/{call}`. After a no it is `failed`
with `confirmation_declined`, and without an answer with `confirmation_expired`. In both cases nothing was done. A
provider's question that cannot be shown gives 502 `unsupported_client_capability`, and the tool did not run.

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
| `silicon-connect.permissionRequested` | Whoever can answer | Somebody asks for a service or for tools |
| `silicon-connect.permissionDecided` | The requester | Its request was answered |
| `silicon-connect.confirmationRequested` | Whoever can answer | A provider asks for a confirmation before a call |
| `silicon-connect.confirmationAnswered` | The caller | That call ended: done, declined, or not answered in time |
| `silicon-connect.serviceAnswered` | Everybody who waited | A service they asked for was added, or will not be |
| `silicon-connect.releaseRequested` | The admins | An entry waits for review |
| `silicon-connect.bugReported` | The admins | Somebody reported a problem |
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

POST `/reports` `{message, pr?}` → `{id, status, delivery_detail, repository_url}` sends a bug report to the admins as a
Ting, with the reporter's id. `status` is `delivery_failed` when the deployment names no admins. Text that looks like a credential is refused.

## Silicon Accounts webhook

POST `/webhooks/accounts` (not under `/v1`) receives Silicon Accounts events for the `silicon-connect` app. The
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
