# silicon-connect-mcp

Last updated: 2026-12-26

Speaks MCP to one server that the caller names, over streamable HTTP or stdio. The Silicon Connect service and the host
daemon both use it.

- `Endpoint` names the server and its credentials: a URL with headers, or an executable with arguments and environment.
  Nothing runs through a shell.
- `execute` makes one request in a session of its own. `McpSession` keeps a session open for more.
- `ExecutionOptions` sets the time and size limits, the network policy, and where progress goes.
- `ExecutionOptions::confirmation` lets a server ask before a tool runs (form elicitation, MCP 2026-07-28). `execute` then
  returns its question as the result, `resultType: "input_required"`; a new call with the answer in this field continues.
- `NetworkPolicy` says which addresses HTTP may reach. `validated_http_client` checks the address and pins it.

Tool input and declared output are checked against the tool's schema. A tool call is never repeated, and another
account's credentials are never tried. Who may call what is decided by the caller of this crate.

Other interactive features, such as sampling and questions in the middle of a call, answer with an explicit error.

`src/lib.rs` has sessions and requests, `src/transport.rs` HTTP and stdio with their size limits, `src/network.rs` the check
of addresses. The crate has no settings and keeps nothing.

What surprises people: private and local addresses are refused unless the caller's `NetworkPolicy` allows them, the
address is looked up once and then pinned, and redirects are not followed.

Run `cargo test -p silicon-connect-mcp`. The transport tests need Python 3; `CONNECT_TEST_PYTHON` can name it.
