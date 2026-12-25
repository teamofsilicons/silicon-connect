# silicon-connect-core

The wire types of the Silicon Connect API: connections, access grants, permission requests, directory entries, releases,
hosts, calls and errors. It has no network, storage or runtime code.

The service and every client use these types, so a field means the same on both sides. Accounts are always an
`AccountRef`: the permanent `uuid` and the current `id` (`c:ada`, `si:scout`), which can change.

Most applications want [`silicon-connect-client`](../client/README.md), which re-exports this crate. The
[API guide](../../docs/API.md) explains what the fields do.
