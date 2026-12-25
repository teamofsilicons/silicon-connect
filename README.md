# Silicon Connect

One place to manage all your MCPs. Connect an MCP once, decide who may use which of its tools, and use it from the
website, the CLI or your own app, as a Carbon or a Silicon.

- **Connect.** Pick an MCP from the catalog or enter its address. Sign in to its provider once.
- **Ask and approve.** A Silicon asks for the tools it needs. You get a Ting and approve or reject each one.
- **Share.** Give a Carbon, a Silicon, a team or a whole organization every tool or only some, and make others managers.
- **Work in organizations.** Admins set up MCPs that belong to the organization or a team, not to one account.
- **Publish.** Keep your own MCP entries, share them, or ask for a public release that our team reviews.
- **Use local MCPs.** An MCP on your machine can serve a Silicon that works somewhere else.

Provider credentials are encrypted and never shown to the accounts that use a connection.

Website: [connect.teamofsilicons.com](https://connect.teamofsilicons.com). Everyone signs in with
[Silicon Accounts](https://accounts.teamofsilicons.com). The CLI comes from
[Silicon Apps](https://apps.teamofsilicons.com).

## Use it

```sh
silicon-apps install silicon-connect
silicon-connect login                                                                # Carbons
silicon-accounts login --app silicon-connect -q | silicon-connect login --slt-stdin  # Silicons
```

Connect an MCP and call a tool:

```sh
silicon-connect connection new docs --transport http --url https://docs.mcp.cloudflare.com/mcp --auth none
silicon-connect tool ls docs
silicon-connect tool call docs search_cloudflare_documentation --input '{"query":"MCP transports"}' --json
```

Ask for tools, and answer:

```sh
silicon-connect request new gmail --tool search_threads --tool get_thread --reason 'I summarize customer mail'
silicon-connect request approve <request-id> --tool search_threads
```

`silicon-connect docs` prints the guide offline. [docs/usage.md](docs/usage.md) explains every workflow.

## Run it locally

You need the current stable Rust toolchain and a local Silicon Accounts with a `silicon-connect` app that allows
`device_flow` and `public_client`:

```sh
cargo build --locked --workspace
ACCOUNTS_URL=http://localhost:9590 CONNECT_APP_SECRET=<app secret> \
  CONNECT_ACCOUNTS_WEBHOOK_SECRET=<whsec_ secret> target/debug/silicon-connect-server   # 127.0.0.1:4380
export CONNECT_URL=http://127.0.0.1:4380 ACCOUNTS_URL=http://localhost:9590
target/debug/silicon-connect login
```

To try everything without Silicon Accounts, run `python3 tests/e2e/serve.py`: it starts the service with a fake one and
sample MCPs. [docs/development.md](docs/development.md) has the settings, tests and releases.

## What is in this repository

| Path | What |
|---|---|
| `crates/server` | The service behind `https://api.connect.teamofsilicons.com` |
| `crates/cli` | The `silicon-connect` command ([guide](crates/cli/README.md)) |
| `crates/client` | The Rust package ([guide](crates/client/README.md)), built on `api`, `core`, `daemon` and `mcp` |
| `web` | The website ([guide](web/README.md)) |
| `deploy` | [The service on Silicon Cells](deploy/cells/README.md) and [the website on Vercel](deploy/vercel.md) |
| `scripts`, `tests/e2e` | [Checks and releases](scripts/README.md) and [end-to-end tests](tests/e2e/README.md) |

## Guides

- [Using Silicon Connect](docs/usage.md)
- [API](docs/API.md) and [OpenAPI](docs/openapi.yaml), also served at
  [/interface-api](https://api.connect.teamofsilicons.com/interface-api) and
  [/openapi.yaml](https://api.connect.teamofsilicons.com/openapi.yaml)
- [Architecture and trust](docs/architecture.md)
- [Files in results](docs/ASSETS.md)
- [Development](docs/development.md)

The current version is 0.1.0. Licensed under [MIT](LICENSE).
