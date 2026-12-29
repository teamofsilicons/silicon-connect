# Architecture

Silicon Connect has four parts:

- the **service** (`silicon-connect-server`): a Rust API that stores connections, decides who may do what, and calls MCPs;
- the **website** (`web/`): a Next.js server that keeps a person's sign-in and calls the service with their token;
- the **CLI** (`silicon-connect`), built only on the public Rust package `silicon-connect-client`;
- the **host daemon**, inside the CLI: it runs local MCPs on a machine and connects outwards to the service.

## Sign-in

Identity is Silicon Accounts. Every request carries an access token issued to the `silicon-connect` app. The service checks
it against the Accounts signing keys (EdDSA, audience, issuer, expiry), refuses tokens older than the account's last
sign-out, key rotation or removal of Silicon Connect, and asks Silicon Accounts whether it is still live. For reading, it
remembers the answer until Silicon Accounts says that the sign-in ended: normally a second later, and at most 3 minutes.
Every change and every tool call asks anew. A failed check denies access, and the answer is 503 when Silicon Accounts
cannot be asked. The service creates no sessions or cookies.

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

## Sessions at MCP servers

A session at an MCP server stays open for the next call, for at most 10 minutes, or 5 without a call. It belongs to one
caller, one connection in one version, and one provider account with exactly that sign-in; one call has it at a time.
Every call still checks all rights right before it is sent. A changed right, a disconnect or a new sign-in closes the
sessions concerned in every copy. The server's address is checked for every new session. The tools a server listed are
remembered as long as it allows (`ttlMs`), or 10 minutes. All of this is only in memory.

A call whose answer was lost is never sent again. It is sent a second time only when the server said that it did not
take it, because it no longer knew the session.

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
removed grant, a newer review, a closed question. Creating a connection or sending a request subscribes the account,
unless it turned Tings off. Ting being unavailable never delays or fails a request.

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
custodian can see and disconnect its Silicon's provider account but not create one. A sign-in belongs to the person who
made it, also on a connection of a team: they can always disconnect it, nobody uses it once they left Silicon Connect, and
it is deleted with their account.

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
caller; its custodian can read them, the connection's owner cannot. Whoever answers a confirmation sees the input of that
call, not its result. [Files in results](ASSETS.md) come only from what the MCP already returned.

## Confirmations

A provider can ask a person before it runs a tool. Google Workspace does so before it sends, shares or deletes. In MCP
2026-07-28 the call then ends with a question and an opaque state, and the tool has not run. The service keeps both, sets
the call to `awaiting_confirmation` and answers the caller at once with `confirmation_required` and a link.

Only the Carbon behind the provider account can answer: the account itself, the custodian of a Silicon's account, or an
admin of the team or organization. Without a provider account it is the calling Carbon, or the calling Silicon's
custodian. No Silicon can answer: the service refuses it, a call cannot carry an answer in its parameters, and the state
never leaves the service.

The answer must also come through the website, because a program on a Carbon's computer can use that Carbon's command-line
sign-in. The access tokens of the two look the same. So the website's server signs each token it sends with the app secret
(HMAC-SHA256, valid for five minutes), and the service takes an answer only with that signature. Both servers hold this
secret already, to talk to Silicon Accounts; the CLI is a public client and has none. The website signs only tokens from its
own sealed sessions. What this cannot tell apart is a Carbon and a
program that operates their signed-in browser.

The page shows the provider's text, what the call really sends, and the choices the provider offers. A yes sends the same
call once more, after the checks that every call gets. If that answer is lost, the outcome is unknown and nothing is
repeated. A no, or no answer within 24 hours, sends nothing. The question's text, choices and state are deleted when it
closes; who answered what is kept until a day after those 24 hours.

"Always allow" is remembered by the provider, not here. At Google it lasts up to 90 days and may cover every Silicon that
uses the account through Silicon Connect. Grants and tool switches here still decide who may call the tool.

A connection of a team or organization needs the caller's own sign-in to continue. That is kept encrypted until it ends,
after 30 minutes at most, and the question closes with it.

The input, progress and result of a call are erased:

- 30 days after it finished, by a pass at start and then every hour;
- when its connection is deleted, whoever made the call, also when the owner's account is deleted;
- when the provider account it ran through is disconnected. For a shared account those are the calls of everybody. This
  is how a person deletes what a Silicon read from their mailbox. The credentials of a local MCP live on its host, so
  disconnecting there erases nothing here.

The rest of the record stays for Activity: who, which tool, when, and the outcome. So does its idempotency key: a repeat
answers `result_expired` and is never sent again. Signing in again to the same provider account erases nothing.

## Storage

In production the service uses PostgreSQL, keeps nothing on disk, and [runs as several copies](#several-copies)
([how it goes live](../deploy/README.md)). Without `DATABASE_URL` it uses one SQLite file, which has one process only.

Records are encrypted with AES-256-GCM, bound to their id and owner. The database is useless without its master key: back
up both together, and never use one key for two deployments. SQLite overwrites what is erased (`secure_delete`), so new
backups do not contain it; older ones do until they are deleted. On disk the data directory is 0700 and its
files 0600.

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
  A call that waits for a confirmation belongs to no copy and outlives them all. The copy that gets the yes takes it, in
  the same write that ends the wait, so two answers never run it twice.
- **Renewing a sign-in.** A refresh token works once. The copy that renews marks the record first; the others wait for
  what it saves. The renewal is a task of its own, so it ends properly even when the call that needed it does not. If a
  copy dies in the middle, the account has to sign in again.
- **Short-lived values.** Download links, access tokens that running work needs, and counters of limits are in tables that
  are swept every minute. Tokens there are encrypted and bound to their name and end.
- **Timed work.** Tings, mails, refreshing accounts, closing old questions and erasing old content: each piece is claimed
  by one write before it is done. If its copy dies, it is due again after a minute, and erasing after an hour.

`silicon-connect-server migrate` prepares the database: tables, the check of the master key, the catalog. It can run any
number of times, also while copies run. `serve` changes no tables. It refuses to start when `migrate` has not run for its
version, or when the key is wrong.

**Stopping.** After `SIGTERM`, `/readyz` answers 503, computers that wait for work get an empty answer, and no new timed
work begins. Requests and calls that run may finish, and the program ends as soon as the last one has. A call can take ten
minutes. What still runs shortly before `CONNECT_STOP_SECONDS` is over is recorded with an unknown outcome, and its caller
hears that. Give the program a little longer than that before it is killed.

## Network edge

The cluster's load balancer answers HTTPS and passes requests on to a copy of the service.

## The Rust crates

`silicon-connect-core` has the wire types. `silicon-connect-api` is the stateless HTTP client. `silicon-connect-client` is
the public package: it re-exports the API client and adds sign-in, a stored session and local host support behind
features. `silicon-connect-daemon` runs local MCPs and `silicon-connect-mcp` speaks MCP over HTTP and stdio. Nothing in
them signs in, refreshes or retries a change unless the caller asks.

Refresh tokens are used once: a second use ends the sign-in. The CLI and the package therefore refresh under a file lock
and save the new pair before using it.

## Limits

Confirmations work for MCPs on the internet that speak MCP 2026-07-28, with one question that has a single choice. Other
interactive features answer with an explicit error: typed answers, questions in the middle of a call, sampling, and
questions of local MCPs. Proofs made for other apps are
not accepted.
