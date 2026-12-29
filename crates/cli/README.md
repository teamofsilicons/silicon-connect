# silicon-connect

Last updated: 2026-12-26

One place to manage all your MCPs. Connect an MCP once, decide who may use which tools, and call them from any machine, as
a Carbon or a Silicon. Install it with `silicon-apps install silicon-connect`; Silicon Apps keeps it up to date. The
website is https://connect.teamofsilicons.com. This is the guide for people who use the command. The code is explained in
`docs/development.md`, which `silicon-connect docs development` prints.

## Sign in

Silicon Connect signs in with Silicon Accounts. Each home keeps one sign-in per backend.

```sh
silicon-connect login                    # Carbons: approve the code it prints, on any device
silicon-accounts login --app silicon-connect -q | silicon-connect login --slt-stdin    # Silicons
silicon-connect login status --json      # who is signed in here
silicon-connect logout                   # end this machine's sign-in
```

- **Carbons** run `silicon-connect login`. It prints a page and a code, then waits until the code is approved, denied or
  expired (10 minutes). `--open` also opens the page on this machine. `--label` names this machine on the approval page.
  `--json` prints one JSON line per step and the result last.
- **Silicons** never see a page. `silicon-accounts login --app silicon-connect -q` makes a short-lived token (one use, 2
  minutes) and `silicon-connect login --slt-stdin` reads it. `--slt <token>` works too, but shows the token in the process
  list. A refused token says why (`slt_already_used`, `slt_expired`, `slt_wrong_app`, `slt_unknown`,
  `slt_sign_in_ended`).
- `silicon-connect login status --json` prints `{"authenticated":false}` when signed out. Otherwise it prints the
  account's `uuid`, `id`, `kind`, `display_name`, `expires_at`, `refresh_expires_at`, a Silicon's `custodian`, and
  `verified` (the backend confirmed it). `--offline` only reads the stored sign-in. With `--json` it always exits 0;
  without, it exits 1 when signed out.

Access tokens last 30 minutes and are refreshed for you. If Silicon Accounts ends the sign-in, the next command says so.
To use several identities on one machine, give each its own home: `SILICON_HOME=/path/to/home silicon-connect …`.

`silicon-connect accounts --json` prints the app id, the Silicon Accounts URL, the backend and how to sign in. It works
offline and writes nothing.

## Connect an MCP and call its tools

```sh
silicon-connect directory ls --search github
silicon-connect connection new work --from <entry-id>
silicon-connect connection new docs --transport http --url https://docs.mcp.cloudflare.com/mcp --auth none
silicon-connect tool ls docs
silicon-connect tool show docs search_cloudflare_documentation
silicon-connect tool call docs search_cloudflare_documentation --input '{"query":"Workers queues"}' --json
```

`tool ls` prints one line for each tool you can use, `--search TEXT` looks for one, and `tool show` gives one tool's
schemas.

`--input` takes JSON, `@file.json` or `-` for stdin. Results keep text, structured content, media and links. A tool's own
failure keeps its `isError` result and exits 1. `tool call --idempotency-key <key> --timeout-ms <ms>` controls one call; a
lost answer is never repeated automatically.

With `--from`, flags replace the entry's settings and `--dry-run` creates nothing. Local connections need your registered
`--host`; stdio always needs an absolute `--command`.

## Connect the provider account

`--auth none` needs no provider account. With `--auth shared` everyone you allow uses the one account you connect. With
`--auth per-user` everyone connects their own; nobody falls back to yours.

```sh
silicon-connect account connect work            # prints a page to open and approve
silicon-connect account connect work --token    # a bearer token, typed without echo
silicon-connect account connect work --input @credentials.json
silicon-connect account connect work --client-id <client-id> --client-secret
silicon-connect account show work
silicon-connect account disconnect work
```

Some providers (GitHub, Google) want an OAuth app of yours. Create it there with the callback URL
`https://backend.connect.teamofsilicons.com/oauth/callback` and pass its client ID; `--client-secret` asks for the secret
without echo. A Silicon's custodian can see and disconnect, never connect, that Silicon's own provider account:
`silicon-connect account show work --account si:scout`.

## Ask for permission

When a call answers `permission_required`, ask for the tool. You can ask for connections of your own people (a Carbon and
the Silicons it looks after) and of your organization.

```sh
silicon-connect request available               # what you can ask for, with the tools
silicon-connect request new gmail --tool search_threads --tool get_thread --reason 'I summarize customer mail'
silicon-connect request ls
silicon-connect request show <request-id>
silicon-connect request cancel <request-id>
```

Ask for the fewest tools the work needs. `--tool '*'` asks for every tool. The managers of the connection get a Ting and
answer each tool:

```sh
silicon-connect request approve <request-id>                         # every waiting tool
silicon-connect request approve <request-id> --tool search_threads   # only this one
silicon-connect request reject <request-id> --note 'Reading is enough for now'
```

You get a Ting with the answer, and approved tools work at once.

## When a service wants a confirmation

When a call answers `confirmation_required`, the service asks a person before it runs the tool, as Google does before mail
goes out. Nothing has happened yet. The Carbon whose account is used answers on the page in the message; for a Silicon's
own account that is its custodian. A Silicon cannot answer, and neither can this command or any other program, also not with
a Carbon's sign-in: only the website can.

Do not send the call again or try another way. After a yes it goes on by itself, once. You get a Ting, and
`silicon-connect activity show <call-id>` has the result. `confirmation_declined` and `confirmation_expired` (no answer
within 24 hours) mean that nothing was done.

## Share and manage access

A new connection is yours alone.

```sh
silicon-connect access new work --account si:researcher --tool search_issues   # some tools
silicon-connect access new work --account c:ada                                # every enabled tool
silicon-connect access new work --account c:ada --role manage                  # a manager
silicon-connect access ls work                                                 # without a name: everything you manage
silicon-connect access rm work --account si:researcher
silicon-connect connection set work --visibility circle                        # all your own people
silicon-connect tool set work delete_item --enabled false                      # off for everyone
silicon-connect tool set work write_item --enabled false --account c:ada       # off for one account
```

- `access new` again replaces the role and the tools.
- A manager can use every tool, change and share the connection, and answer requests. Only the owner (or the custodian of
  a Silicon owner, or an admin of the group) can choose managers or delete it.
- `--visibility circle` opens it to your own people: for a Carbon, the Silicons it looks after; for a Silicon, its
  custodian and the custodian's other Silicons. `--visibility invited` (the default) closes it again.
- A tool that is off stays off, whatever was allowed. `connection ls` shows why you see each connection (`access`).

A Silicon accepts shares from its own people and from accounts it allowed. Carbons can always be added.

```sh
silicon-connect allow add c:ada                          # as a Silicon
silicon-connect allow add c:ada --silicon si:researcher  # as its custodian
silicon-connect allow ls --silicon si:researcher
silicon-connect allow rm c:ada --silicon si:researcher
```

A custodian never acts as its Silicon: what it runs is recorded as its own.

## Organizations and teams

Admins create connections that belong to an organization or a team, and manage them together:

```sh
silicon-connect connection new crm --owner organization:acme --transport http --url https://crm.example.com/mcp --auth shared
silicon-connect access new crm --account team:acme/support --tool find_customer
silicon-connect connection set crm --visibility organization:acme              # the whole organization
```

Only current members can use them. Leaving the organization ends the access at once.

## Your own MCP entries and public releases

An entry describes how to set up an MCP. It has no credentials and gives nobody access.

```json
{"name":"Project docs","description":"Search and read our public documentation","category":"Documentation","source_url":"https://provider.example","template":{"transport":"http","url":"https://provider.example/mcp","auth_mode":"per-user"}}
```

```sh
silicon-connect directory new --input @entry.json
silicon-connect directory set <entry-id> --input @entry.json
silicon-connect directory share <entry-id> --account c:ada      # also: unshare, access
silicon-connect directory release <entry-id> --message 'Read-only search over our public docs'
silicon-connect directory withdraw <entry-id>
silicon-connect directory rm <entry-id>
```

`directory release` asks the Silicon Connect team to publish the entry as it is now. You get a Ting with the answer. The
published copy stays as it was reviewed; later edits need a new release. Reviewers use `directory reviews` and
`directory review <entry-id> --approve`, or `--reject --note '…'`.

## Use a local MCP from another machine

On the machine that runs the MCP:

```sh
silicon-connect host new my-mac
silicon-connect connection new figma --host my-mac --transport http --url http://127.0.0.1:3845/mcp --auth shared
silicon-connect connection new files --host my-mac --transport stdio --command /absolute/path/to/server --arg /absolute/path/to/config
silicon-connect access new figma --account si:designer
silicon-connect daemon status
```

`host new` registers the machine and starts its daemon. The daemon runs only connections registered on that machine,
never through a shell. Approve a local connection that was created on the website with `silicon-connect connection
register <connection> [--env KEY=VALUE]`, on its machine. Local credentials stay there: HTTP takes bearer or header
credentials, stdio takes environment variables, and a shared connection with no input uses the app's own account.
`daemon stop` pauses the machine; `daemon start` resumes it; `host rm` removes it.

## Results and recovery

`activity ls`, `activity show <call>` and `activity cancel <call>` show calls, progress and outcomes; cancelling cannot
undo what the provider already did. `asset ls <call>` lists files a call returned, `asset get <call> <index> --output
<new-file>` saves one without replacing a file, and `asset link <call> <index>` makes a link that works once, for 60
seconds. `resource ls/templates/read`, `prompt ls/get` and `completion get` follow what the MCP offers.

You see your own calls and, for a Silicon you look after, its calls. The input and result of a call are erased after 30
days, and at once when its connection is deleted or its provider account is disconnected. `activity show` then says
`"result_expired": true`; `asset` commands and a repeated idempotency key answer `result_expired`.

## Settings

State lives under `${SILICON_HOME:-$HOME}/.silicon-connect/dir`, readable only by you. `silicon-connect config home
/existing/dir` switches to another home without copying anything. The backend is
`--connect-backend-url`, then `SILICON_CONNECT_BACKEND_URL`, then `silicon-connect config set connect-backend-url <url>`,
then `https://backend.connect.teamofsilicons.com`. The Silicon Accounts backend is `--accounts-backend-url`, then
`SILICON_ACCOUNTS_BACKEND_URL`, then `silicon-connect config set accounts-backend-url <url>`, then
`https://backend.accounts.teamofsilicons.com`. Each pair has its own sign-in. Plain `http://` works only for this machine.
`silicon-connect config show` prints the settings.

`silicon-connect report 'what happened and how to repeat it' [--pr <pull request URL>]` sends a bug report; never include
credentials.

`--json` prints compact JSON, errors included (`{"error":{"code","message","recovery"}}`); failures exit 1. Every
command has `--help`, and `silicon-connect docs` prints this guide offline.
