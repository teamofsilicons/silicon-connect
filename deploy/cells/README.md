# Silicon Connect on Silicon Cells

Production moved to [its own server](../server/README.md) on 25 December 2026 and no longer uses Cells. The image built
here is still the one that server runs; the rest of this page describes how the service ran on Cells.

Run Silicon Connect's Rust backend as a Cells persistent service with the cell's PostgreSQL
database. `api.connect.teamofsilicons.com` is a thin HTTPS proxy in front of it, for clients,
local host daemons, provider OAuth callbacks and Accounts webhooks. It holds no
application records and runs no MCP tools. The website runs on Vercel.

## Runtime and authentication

The service uses the runtime's `CELLS_DATABASE_URL` and outbound HTTP(S) proxy.
Do not override `CELLS_*`, proxy settings or the database gate, publish container
ports, mount the host filesystem, or install production registry credentials.
The guest uses UID10001, a read-only root and bounded temporary storage. The
runtime owns its lifecycle. PostgreSQL is durable; `/tmp/silicon-connect` is scratch only.

Cells consumes `Authorization` as its own session credential. The edge therefore
overwrites `X-Connect-Authorization` with the incoming bearer, removes upstream
`Authorization`, and injects the cell's **publishable** API key. The service
validates Cells' request context and then performs its normal Accounts or host
token checks on the transported bearer. The custom header grants no authority by
itself. Public health/discovery, OAuth callbacks and signed Accounts webhooks
continue to use their existing application rules. An Accounts app link to the
cell is unnecessary for this direct Accounts-token integration.

Use [Caddyfile.example](Caddyfile.example) for the API site. Leave unrelated hosts intact.
Connect to `api.cells.teamofsilicons.com` with normal verified TLS and that SNI,
and send the fixed cell hostname as `Host`. This selects the cell at the origin
without passing through the wildcard Cells CDN's 120-second response deadline.
Remove caller-supplied Cells/CDN and forwarding headers. No CDN signing secret
belongs on this edge. Preserve the original path after `/services/silicon-connect`.
Caddy automatically handles upgrades and streams. The edge also limits how many requests it has in Cells at
once, by kind, and lets the rest wait: the comment in the example says why. The Cells outer service
middleware, service proxy, origin Caddy route and Silicon Connect edge need the bounded
630-second response deadline to preserve Silicon Connect's maximum 600-second MCP call.
The origin route must match only this cell's `/services/silicon-connect` prefix; leave
unrelated routes at their existing limits. The initial
Cells 30-second deadline cannot serve a long synchronous tool call. Silicon Connect's
local host long-poll returns within 20 seconds.

The cell and service must allow `https://connect.teamofsilicons.com` as an origin.
Never strip Origin merely to evade an origin policy. Existing local results can
be 16MiB and Silicon Connect admits 20MiB requests. The Cells deployment must support the
bounded 20MiB service ingress limit before deploying Silicon Connect. The initial Cells
0.1.0 8MiB service limit is not
sufficient. Do not silently lower Silicon Connect's existing result limits.

Run `python3 deploy/cells/check-edge.py --caddy /absolute/path/to/caddy` to verify
the exact bridge against a disposable HTTPS upstream. It checks spoofed-header
replacement, missing authentication, verified upstream TLS, raw body preservation
and the routed path/query without using any real credentials or remote service.

## Image preparation

[The workflow](../../.github/workflows/cells.yml) builds the selected Git commit on
native `ubuntu-24.04-arm`, runs the server/core/MCP tests plus the explicitly
enabled PostgreSQL runtime test against a disposable PostgreSQL16
database, checks execution with a
read-only root and no network, then publishes `ghcr.io/teamofsilicons/silicon-connect-server`.
The builder is official Rust1.98.1 and the runtime is Debian Bookworm; both base
indexes are digest-pinned. Runtime apt package resolution can change, so the
resulting manifest digest and workflow receipt identify the deployable artifact.
The image contains source-built executable bytes and system certificates, never
app secrets, encryption keys, local data or author sessions.

The workflow's `CONNECT_CELLS_IMAGE_RECEIPT` log/summary records source revision,
manifest/config/layer digests and build-input hashes. Select its exact digest,
never a mutable tag. A new GHCR package defaults private. Use GitHub's ordinary
package settings to make this reviewed application image public, then verify an
anonymous pull using an empty Docker configuration. Keep the registry allowlist
unchanged. No Cells deployment happens in this workflow.

For a local build, export only the frozen tracked source:

```sh
git archive HEAD | tar -x -C /absolute/path/to/empty-build-context
docker build --platform linux/arm64 \
  -f /absolute/path/to/empty-build-context/deploy/cells/Dockerfile \
  --build-arg SOURCE_REVISION="$(git rev-parse HEAD)" \
  -t silicon-connect-cells:review /absolute/path/to/empty-build-context
```

## Author and secrets

Use the cell's author account. Keep the cell creation receipt private:
it contains the database password and secret API key. Grant any additional
authors through the ordinary Cells API; do not borrow another person's session.

`CONNECT_MASTER_KEY` is 32 random bytes as 64 hex characters. It encrypts every record:
keep a private copy, since the database cannot be read without it. Put it and `CONNECT_APP_SECRET`, `CONNECT_ACCOUNTS_WEBHOOK_SECRET`, and any
configured `POSTMARK_SERVER_TOKEN` in Cells Secrets through file/stdin or in-memory
API calls. Never put values in service definitions, image layers, process
arguments, logs or Git. `CONNECT_REPORT_TO` names who receives bug
reports, once a Postmark token is set.
Store only the publishable cell key in the edge's protected environment file.

[service.example.json](service.example.json) contains only public settings.
`CONNECT_ADMINS` lists the Accounts uuids that run it, separated by commas: they enter the
providers' keys, add services and review public releases. Without it nobody can. Select
the verified manifest digest before deployment. The service name is `silicon-connect`.
Wait for the actual running instance and verify its health/source revision; an
accepted deploy response alone is not readiness.

## Release order

Schema changes run when the service starts, so never roll back only the binary after a
release that changed the schema: put the edge in maintenance and restore a database
backup made before it, or fix forward. Never run two writers on one database.
