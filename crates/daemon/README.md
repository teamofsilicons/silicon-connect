# silicon-connect-daemon

The outbound host connector, embedded in the `silicon-connect` CLI (`silicon-connect daemon run`, started by `silicon-connect host new` and
`silicon-connect daemon start`). `silicon-connect-client`'s `local` feature exposes the registry helpers and explicit run/start/stop/status
operations; the daemon installs no system service and has no updater (Silicon Apps updates the CLI).

The daemon long-polls the service with its host token through the stateless `silicon-connect-api` client, runs only endpoints
registered in its local registry, and keeps a durable job journal. Jobs carry ids and MCP params, never executable
paths, URLs or provider credentials. Each job is checked against the registered connection, the caller's local provider
account, its deadline and the concurrency limit (four jobs). A restart marks unfinished work outcome-unknown; result
uploads are retried by job id, provider actions never are.

The registry (`registry.json`, mode 0600) holds the host token, registered endpoints and local provider credentials.
The owner and each caller's personal provider account are keyed by Silicon Accounts uuid, which the service sends with
each job, never by an id that can change.

Local registry changes cancel affected jobs and health probes on the next 250 ms control tick. A gateway poll in flight
is drained because it may already hold a leased job; newly registered connections can therefore wait for the current
20-second poll. Local account changes also invalidate pooled provider sessions, which are kept per connection and
caller.

MCP HTTP and stdio sessions and bounded local result assets live in `silicon-connect-mcp` and the daemon's runtime.

Run `cargo test -p silicon-connect-daemon` for outbound execution, duplicate-lease and restart protection, local credential
isolation, registry reloads and copied result files.
