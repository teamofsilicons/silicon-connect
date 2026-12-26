# Silicon Connect

Last updated: 2026-12-26

Connect the services you use once, such as Gmail, Notion or GitHub, and decide what each Silicon may do with them.

- **Connect.** Press Connect and sign in to the provider. Any MCP server works by its address too.
- **Allow.** Any Silicon can ask you for a service. You get a Ting, allow it or not, and switch off what it may not do,
  such as sending. You can change it at any time.
- **Ask for a service.** One that is not ready collects who waits for it, and tells them when it is.
- **Share.** Give a Carbon, a Silicon, a team or a whole organization everything or only some of it.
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

Connect a service, or any MCP by its address, and call a tool:

```sh
silicon-connect service ls
silicon-connect service connect notion
silicon-connect connection new docs --transport http --url https://docs.mcp.cloudflare.com/mcp --auth none
silicon-connect tool ls docs
silicon-connect tool call docs search_cloudflare_documentation --input '{"query":"MCP transports"}' --json
```

As a Silicon, ask somebody for one of their services. They answer:

```sh
silicon-connect service check gmail --from c:ada
silicon-connect request new gmail --from c:ada --permission read --reason 'I summarize customer mail'
silicon-connect request approve <request-id>
```

`silicon-connect docs` prints the guide offline. [docs/usage.md](docs/usage.md) explains every workflow.

## Run it locally

You need the current stable Rust toolchain and a local Silicon Accounts with a `silicon-connect` app that allows
`device_flow` and `public_client`:

```sh
cargo build --locked --workspace
SILICON_ACCOUNTS_BACKEND_URL=http://localhost:9590 CONNECT_APP_SECRET=<app secret> \
  CONNECT_ACCOUNTS_WEBHOOK_SECRET=<whsec_ secret> target/debug/silicon-connect-server   # 127.0.0.1:4380
export SILICON_CONNECT_BACKEND_URL=http://127.0.0.1:4380 SILICON_ACCOUNTS_BACKEND_URL=http://localhost:9590
target/debug/silicon-connect login
```

To try everything without Silicon Accounts, run `python3 tests/e2e/serve.py`: it starts the service with a fake one and
sample MCPs. [docs/development.md](docs/development.md) has the settings, tests and releases.

## What is in this repository

| Path | What |
|---|---|
| `crates/server` | The service behind `https://backend.connect.teamofsilicons.com` ([how it works](crates/server/README.md)) |
| `crates/cli` | The `silicon-connect` command ([guide](crates/cli/README.md)) |
| `crates/client` | The Rust package ([guide](crates/client/README.md)), built on `api`, `core`, `daemon` and `mcp` |
| `web` | The website ([guide](web/README.md)) |
| `deploy` | [How it goes live](deploy/README.md): the backend on its own server, the website on Vercel |
| `scripts`, `tests/e2e` | [Checks and releases](scripts/README.md) and [end-to-end tests](tests/e2e/README.md) |

Each folder has a README that explains its code. When you change code in a folder, update its README and the date in it.

## Guides

- [Using Silicon Connect](docs/usage.md)
- [API](docs/API.md) and [OpenAPI](docs/openapi.yaml), also served at
  [/interface-api](https://connect.teamofsilicons.com/interface-api) and
  [/openapi.yaml](https://backend.connect.teamofsilicons.com/openapi.yaml)
- [Architecture and trust](docs/architecture.md)
- [Files in results](docs/ASSETS.md)
- [Development](docs/development.md)

The current version is 0.3.0. Licensed under [MIT](LICENSE).
