# silicon-connect-core

Last updated: 2026-12-26

The wire types of the Silicon Connect API: connections, access grants, permission requests, directory entries, releases,
hosts, calls and errors. It has no network, storage or runtime code.

The service and every client use these types, so a field means the same on both sides. Accounts are always an
`AccountRef`: the permanent `uuid` and the current `id` (`c:ada`, `si:scout`), which can change.

Most applications want [`silicon-connect-client`](../client/README.md), which re-exports this crate. The
[API guide](../../docs/API.md) explains what the fields do.

## Use it

All types are in `src/lib.rs`, the public addresses in `src/endpoints.rs`. It has no settings and keeps no data.
`cargo test -p silicon-connect-core` checks that it builds; the tests of the API client and the service cover the types.

A new field needs a default (`#[serde(default)]`), because the service, the website and the command are updated at
different times. Change [docs/openapi.yaml](../../docs/openapi.yaml) and `web/lib/connect.ts` with it.
