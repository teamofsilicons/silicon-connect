# Architecture

Silicon Connect has four parts:

- the **service** (`silicon-connect-server`): a Rust API that stores connections, decides who may do what, and calls MCPs;
- the **website** (`web/`): a Next.js server that keeps a person's sign-in and calls the service with their token;
- the **CLI** (`silicon-connect`), built only on the public Rust package `silicon-connect-client`;
- the **host daemon**, inside the CLI: it runs local MCPs on a machine and connects outwards to the service.

## Sign-in

Identity is Silicon Accounts. Every request carries an access token issued to the `silicon-connect` app. The service checks
it against the Accounts signing keys (EdDSA, audience, issuer, expiry), refuses tokens older than the account's last
sign-out, key rotation or removal of Silicon Connect, and asks Silicon Accounts on every request whether it is still
live. A failed check denies access. The service creates no sessions or cookies.

Records use an account's permanent uuid and show its current `c:`/`si:` id. An `accounts` table caches the kind, id,
profile, custodian and revocation time. It is filled from tokens, lookups and the signed Accounts webhook, which is
handled once per event and only applies newer information. Webhooks can narrow what an account may do or refresh what is
shown; they never grant anything by themselves. Custodian data that gives somebody access is checked again after ten
minutes.

## Who may do what

A connection has one owner: a Carbon, a Silicon, an organization or a team. For each request the service works out one
reason why the caller may use it, in this order:

1. the owner; the custodian of a Silicon owner; an admin of the owning organization or team;
2. an account with a `manage` grant;
3. a member of the group, or of the owner's circle, when the connection is open to them;
4. an account, team or organization with a `use` grant.

Owners, custodians and group admins can do everything, including deleting it and choosing managers. Managers can change
and share it and answer requests. Everyone else can only use it. A custodian never acts as its Silicon.

A `use` grant covers every enabled tool or a list of named ones. Several grants that cover one account add up. Named
tools cover listing and calling those tools only, not resources, prompts or completions. Tool switches, for everyone or
for one account, are applied last and always win.

Organization membership is read from Silicon Organizations with the caller's own token on every request. A connection of
a group is only for current members: leaving the organization ends direct grants too. Sharing with a Silicon outside the
sharer's circle needs that Silicon, or its custodian, to allow the sharer first. When an owner removes Silicon Connect,
its connections are closed to others; when it is deleted, they are deleted.

## Permission requests

Somebody who can find a connection but not use it, or only use some of its tools, can ask for more. The request stores
the tool names, their descriptions as the MCP gave them, and the reason. Managers decide each tool. An approval changes
the requester's grant and the request under one lock per connection, so two answers cannot cross. If the service stops
between the two writes, the request stays pending and the same answer gives the same result.

The names of a connection's tools become known when a manager lists them. Before that a request can name any tool, and
managers see the name without a description.

## Tings

Every notice is written to an outbox in the same transaction as the change it reports, then delivered to Silicon Ting
with an idempotency key for up to 13 days. It is dropped when the subject has changed since: an answered request, a
removed grant, a newer review. Creating a connection or sending a request subscribes the account, unless it turned Tings
off. Ting being unavailable never delays or fails a request.

## Services

`crates/server/catalog/services.json` describes the services people connect by name: the official MCP server, how to sign
in, and permissions that group its tools. What an admin changes or adds is stored on top of it. Granted access keeps the
permission (`group:read`), not its tools, so an edit reaches everybody who has it at once. The provider is asked for the
access of all permissions when somebody signs in; which of them a Silicon may use is enforced here.

An OAuth app belongs to a provider's issuer and is used only for a connection to the exact address of a service that
names that issuer. Otherwise any MCP that claims to sign in with Google would receive tokens of our app.

Any Silicon can ask any person for a service. The request names the person and the service, not a connection, so it says
nothing about what they have; approving it needs a connection of theirs. Limits on waiting and daily requests, and
blocking, keep this from being a nuisance.

## Catalog and releases

The catalog has three sources: entries checked by the Silicon Connect team (`featured`), a bundled and attributed
community list, and releases approved by admins. It is public. Personal entries are visible to their creator, the
creator's custodian and the accounts they are shared with.

A release request stores a copy of the entry. Admins judge that copy and answer for its version; approving publishes
the copy. The creator can keep editing without changing what the public sees. Admins are the accounts named by the
deployment.

An entry is only a description. Creating a connection copies its settings, with its own permissions and credentials. A
command in an entry is never permission to run it: a local MCP still has to be registered on its own host with an
absolute path.

## Provider accounts

`shared` connections use the connection's one provider account; `per-user` ones use the caller's and never fall back. A
custodian can see and disconnect its Silicon's provider account but not create one.

OAuth starts from the MCP's own metadata: protected-resource discovery, the first advertised authorization server
(RFC 8414 or OpenID metadata), and the scopes of the service or of the provider's challenge. PKCE with S256, the issuer, an exact callback
URL and the account are bound to each attempt. Silicon Connect uses, in order: the client ID and secret given for this
account, the app that the admins entered for that issuer, its Client ID Metadata Document, and dynamic
registration. Client secrets, access tokens and refresh tokens are encrypted and never returned. An uncertain refresh is
not retried. Disconnecting or connecting again invalidates sign-ins that are still in progress.

## Running a call

Cloud HTTP MCPs are called over HTTPS with no redirects. The service checks that the address is public and pins it.
Exceptions for private addresses exist for local fixtures, and only the operator can set them.

Local MCPs run through a registered host. The daemon connects outwards with a host token and asks for work. A job has the
connection ID, method, params and the caller, never a command, URL or credential: those live in the host's own registry,
which decides what may run. Sessions are separate per connection and caller. The daemon writes a job to its journal
before it runs it, repeats only the upload of a finished result, and marks unfinished work as unknown after a restart. It
checks registered MCPs with short protocol handshakes, never with tool calls; a failed check never blocks an allowed call.

Right before a call is sent, the service checks again: the account's sign-in, its access, the connection's version, the
provider account and the tool. Access that changes while a call waits cancels it. Tool input and declared output are
checked against the tool's schema.

A call records its caller, provider account, method, times, progress and outcome. Results are encrypted and belong to the
caller; its custodian can read them, the connection's owner cannot. [Files in results](ASSETS.md) come only from what the
MCP already returned.

## Storage

In production the service is one process on [its own server](../deploy/server/README.md) with one SQLite file, copied to
S3 every hour. A SQLite file has one process only. With `DATABASE_URL` the service uses PostgreSQL instead, keeps nothing
on disk, and [runs as any number of copies](#several-copies).

Records are encrypted with AES-256-GCM, bound to their id and owner. The database is useless without its master key: back
up both together, and never use one key for two deployments. On disk the data directory is 0700 and its files 0600.

Public IDs are allocated in the same transaction as the record they name. They walk through every three-character
combination of letters and digits (62³ = 238,328) in a shuffled order, then four characters, and so on. A deleted ID is
not used again.

## Several copies

With PostgreSQL, any copy can take any request. Nothing that matters is in one copy's memory:

- **Writing.** Every transaction that writes first takes one lock in the database. So writes run one after the other, as
  they do with SQLite, and what a transaction read is still true when it writes.
- **Locks.** Work that takes longer than a transaction, such as answering a permission request, holds a named lock. All
  locks of a copy are on one connection. If that connection is lost, PostgreSQL gives the locks away while their holders
  go on. What must never happen twice is therefore also decided by one write: renewing a sign-in, handing out a job,
  sending a Ting or a mail.
- **Messages.** A copy tells the others which call or host changed, never what is in it (`NOTIFY`). Messages can get
  lost, so everybody who waits also looks for themselves every five seconds.
- **Calls.** `pending_calls` names every call that is not over and the copy that took it. A copy renews its entries every
  ten seconds. When it has not done so for forty seconds, another copy ends its calls: outcome unknown, never repeated.
- **Renewing a sign-in.** A refresh token works once. The copy that renews marks the record first; the others wait for
  what it saves. The renewal is a task of its own, so it ends properly even when the call that needed it does not. If a
  copy dies in the middle, the account has to sign in again.
- **Short-lived values.** Download links, access tokens that running work needs, and counters of limits are in tables that
  are swept every minute. Tokens there are encrypted and bound to their name and end.
- **Timed work.** Tings, mails, and refreshing accounts: each piece is claimed by one write before it is done. If its copy
  dies, it is due again after a minute.

`silicon-connect-server migrate` prepares the database: tables, the check of the master key, the catalog. It can run any
number of times, also while copies run. `serve` changes no tables. It refuses to start when `migrate` has not run for its
version, or when the key is wrong.

**Stopping.** After `SIGTERM`, `/readyz` answers 503, computers that wait for work get an empty answer, and no new timed
work begins. Requests and calls that run may finish, and the program ends as soon as the last one has. A call can take ten
minutes. What still runs shortly before `CONNECT_STOP_SECONDS` is over is recorded with an unknown outcome, and its caller
hears that. Give the program a little longer than that before it is killed.

## Network edge

Caddy on the same server answers HTTPS and passes requests on to the service.

## The Rust crates

`silicon-connect-core` has the wire types. `silicon-connect-api` is the stateless HTTP client. `silicon-connect-client` is
the public package: it re-exports the API client and adds sign-in, a stored session and local host support behind
features. `silicon-connect-daemon` runs local MCPs and `silicon-connect-mcp` speaks MCP over HTTP and stdio. Nothing in
them signs in, refreshes or retries a change unless the caller asks.

Refresh tokens are used once: a second use ends the sign-in. The CLI and the package therefore refresh under a file lock
and save the new pair before using it.

## Limits

Interactive MCP features such as elicitation and sampling answer with an explicit error. Proofs made for other apps are
not accepted.
