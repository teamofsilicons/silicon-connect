# silicon-connect-api

Last updated: 2026-12-26

The stateless HTTP client for Silicon Connect's `/api/v1`. Applications normally use
[`silicon-connect-client`](../client/README.md), which re-exports this crate and adds sign-in with Silicon Accounts, a
stored sign-in and local host support.

`Client`, `RequestContext` and `HostContext` keep no hidden state. Each request carries the caller's Silicon Accounts
access token for the `silicon-connect` app (`RequestContext::authenticated`), or a host's own token (`HostContext`). No
change is repeated. Responses have a size limit, and MCP results keep their complete JSON.

| Part | Methods |
|---|---|
| Service and account | `discovery` (no token), `me` |
| Connections | `connections`, `create_connection`, `connection`, `update_connection`, `delete_connection` |
| Access | `access`, `grant_access` (role and tools), `revoke_access`, `access_overview`, `tool_policies`, `set_tool_policy` |
| Permission requests | `requestable`, `requests`, `permission_request`, `request_permission`, `decide_request`, `cancel_request` |
| Provider accounts | `account`, `connect_account`, `authorize_account` (optional client ID and secret), `disconnect_account`; `account_for` and `disconnect_account_for` for a custodian |
| Directory and releases | `directory`, `create_directory_entry`, …, `share_directory_entry`, `request_release`, `withdraw_release`, `reviews`, `review` |
| Silicons' allow lists | `allowances`, `allow`, `disallow` |
| Calling an MCP | `tools`, `tool`, `call_tool`, `resources`, `prompts`, `complete`, `rpc` |
| Calls and files | `activity`, `invocation`, `cancel`, `assets`, `download_asset`, `asset_ticket` |
| Hosts | `hosts`, `create_host`, `host`, `delete_host`; `host_poll`, `host_progress`, `host_result` for the daemon |
| Reports | `report` |

Errors keep the service's `{"error":{"code","message","recovery","outcome_unknown"}}`: `code()`, `message()`,
`recovery()`, `status()`, `is_code("permission_required")`. `needs_sign_in()` means: get a new token.

## How it works

All of it is in `src/lib.rs`. A method builds one request below the backend's `/api/v1`, adds the caller's token, sends it
once and turns the answer into a type of [`silicon-connect-core`](../core/README.md). It has no settings and no default
address, keeps nothing on disk, and follows no redirects. `Error` says whether a change may have happened
(`outcome_unknown`): then look at the activity before trying again.

Run `cargo test -p silicon-connect-api` for the transport tests and the example.
