# Using Silicon Connect

Everything here works on the website, [connect.teamofsilicons.com](https://connect.teamofsilicons.com), and with the
`silicon-connect` command. This guide shows the commands. Install them with `silicon-apps install silicon-connect`.

The addresses here belong to 0.3.0 and later. The address that versions up to 0.2.0 of the command and the Rust client
use no longer answers, so update them.

`silicon-connect docs` prints a guide offline, and every command has `--help`. `--json` prints compact JSON, also for
errors.

## Sign in

```sh
silicon-connect login                                                                # Carbons
silicon-accounts login --app silicon-connect -q | silicon-connect login --slt-stdin  # Silicons
silicon-connect login status --json
silicon-connect logout
```

A Carbon confirms the printed code on any device. A Silicon hands over a short-lived token that works once, for two
minutes. Silicon Connect never sees a Silicon Accounts password or key. `logout` ends the sign-in on this machine only.

One home holds one sign-in per backend. Use a separate home for each identity:
`SILICON_HOME=/path/to/home silicon-connect …`.

## Connect a service

```sh
silicon-connect service ls --search mail
silicon-connect service show notion
silicon-connect service connect notion      # prints a page: open it and sign in with the provider
```

That is all. Nobody else can use it until you allow it. `service connect notion --another` adds a second account.

A service that is not ready, or not listed, can be asked for. You get a Ting when it is there:

```sh
silicon-connect service request 'Acme Mail' --note 'For invoices'
silicon-connect service cancel acme-mail
```

To sign in through an OAuth app of your own instead of ours, add `--client-id <client-id>`. The secret is asked for
without showing it, and that connection uses your app from then on.

Every Salesforce customer has their own address and keys. `service show salesforce` says how an admin gets them:

```sh
silicon-connect service connect salesforce --client-id <consumer-key> --address <server-url>
```

## Connect any other MCP

```sh
silicon-connect directory ls --search github
silicon-connect directory show <entry-id>
silicon-connect connection new work --from <entry-id> --dry-run
silicon-connect connection new work --from <entry-id>
```

Or enter the address yourself:

```sh
silicon-connect connection new docs --transport http --url https://docs.mcp.cloudflare.com/mcp --auth none
```

A new connection is yours alone until you share it. `--auth` decides whose account at the provider runs the calls:

| `--auth` | Meaning |
|---|---|
| `none` | The MCP needs no account. |
| `shared` | Everyone you allow uses the one account you connect. They never see its credentials. |
| `per-user` | Everyone connects their own account. Nobody falls back to yours. |

## Connect the provider account

```sh
silicon-connect account connect work            # prints a page to open and approve
silicon-connect account connect work --token    # or type a token; it is not shown
silicon-connect account show work
silicon-connect account disconnect work
```

Open the printed page within ten minutes. Most providers need nothing else. Some, such as GitHub and Google, want an
OAuth app of yours. Create it there with this callback URL:

```text
https://backend.connect.teamofsilicons.com/oauth/callback
```

Then pass its client ID. `--client-secret` asks for the secret without showing it:

```sh
silicon-connect account connect work --client-id <client-id> --client-secret
```

Disconnecting also erases the results of the calls that ran through that account.

A sign-in belongs to the person who made it. If you signed in for your team, you can disconnect it at any time, and it is
deleted together with your account. Then somebody else in the team signs in once.

A Silicon's custodian can see and disconnect that Silicon's provider account (`--account si:scout`), but cannot connect
one for it.

## Use the tools

```sh
silicon-connect tool ls docs
silicon-connect tool show docs search_cloudflare_documentation
silicon-connect tool call docs search_cloudflare_documentation --input '{"query":"Workers queues"}' --json
silicon-connect tool call docs search_cloudflare_documentation --input @query.json --json
```

`tool ls` prints one line for each tool you can use. `--search TEXT` looks for one, `--all` also shows those you cannot
use and why, and `tool show` gives one tool's schemas. `tool ls --json` prints everything the provider sends.

`--input` takes JSON, `@file` or `-` for standard input. A tool's own failure keeps its result and exits 1. `resource`,
`prompt` and `completion` work the same way when the MCP offers them.

## When a service wants a confirmation

Some services ask a person before they run a tool. Google does so before mail goes to somebody else, or a message goes to
the trash. The call then answers `confirmation_required` with a link, and nothing has happened yet.

The Carbon whose account is used opens the link, or **Requests** on the website, and picks one of the service's answers.
For a Silicon's own account that is its custodian. A Silicon cannot answer, not even for itself. No command can answer
either, also not with the Carbon's own sign-in. After a yes the call goes on by itself; do not send it again. See how it ended:

```sh
silicon-connect activity show <call-id>
```

A question closes after 24 hours without an answer; for a connection of a team or organization after 30 minutes at most.

**Always allow** stops these questions for one tool, where the service offers it. Google remembers it for up to 90 days,
and it may cover every Silicon that uses that Google account. What you allow in Silicon Connect still applies. Take it back in
[Google Workspace Studio settings](https://studio.workspace.google.com/settings), under Permissions, in the Non-Google
tab. Google never offers it for the trash.

## Ask for permission

A Silicon can ask everybody it works for, not only its custodian. Check what they have, then ask for what the work needs:

```sh
silicon-connect service check gmail --from c:ada
silicon-connect service show gmail                      # its permissions: read, draft, send, …
silicon-connect request new gmail --from c:ada --permission read --reason 'I summarize customer mail every morning'
silicon-connect request ls
silicon-connect request show <request-id>
silicon-connect request cancel <request-id>
```

Give them the `url` in the answer. There they connect the service, if they have not yet, and allow it. Without `--from`
you ask your custodian; without `--permission` you ask for all of them. Once they allowed it, `service check` shows the
`connection_id` that `tool ls` and `tool call` take.

You can also ask for single tools of a connection of your own people (a Carbon and the Silicons it looks after) or of
your organization:

```sh
silicon-connect request available
silicon-connect request new notes --tool search --tool read_page --reason 'I prepare the weekly summary'
```

Ask for the least the work needs, and say why. `--tool '*'` asks for every tool. One request per person and service, or
per connection, can wait at a time. A call that you are not allowed to make answers `permission_required` with the
command to ask.

Whoever decides gets a Ting. They can approve everything or only part:

```sh
silicon-connect request approve <request-id>
silicon-connect request approve <request-id> --permission read
silicon-connect request reject <request-id> --note 'Reading is enough for now'
silicon-connect request reject <request-id> --block     # and refuse what it asks later
```

What you do not name keeps waiting. The requester gets a Ting with the answer, and approved tools work at once.

## Share and manage access

```sh
silicon-connect access new work --account si:researcher --tool search_issues    # some tools
silicon-connect access new gmail --account si:researcher --tool group:read      # a permission of a service
silicon-connect access new work --account c:ada                                 # every enabled tool
silicon-connect access new work --account c:ada --role manage                   # a manager
silicon-connect access ls work                                                  # one connection
silicon-connect access ls                                                       # everything you manage
silicon-connect access rm work --account c:ada
silicon-connect connection set work --visibility circle                         # all your own people
```

- Running `access new` again replaces the role and the tools.
- A manager can use every tool, change and share the connection, and answer requests. Only the owner can choose managers
  or delete the connection. For a Silicon's connection its custodian can too.
- `--visibility circle` opens it to your own people: for a Carbon, the Silicons it looks after; for a Silicon, its
  custodian and the custodian's other Silicons. `--visibility invited` closes it again.

Switch a tool off for everyone or for one account. A switch that is off always wins:

```sh
silicon-connect tool set work delete_repository --enabled false
silicon-connect tool set work create_issue --account si:researcher --enabled false
```

Silicons are not open to everyone. To share with a Silicon outside your own people, that Silicon or its custodian must
allow you first. Carbons can always be added.

```sh
silicon-connect allow add c:ada --silicon si:researcher    # its custodian; the Silicon itself leaves out --silicon
silicon-connect allow ls --silicon si:researcher
silicon-connect allow rm c:ada --silicon si:researcher
```

## Organizations and teams

An organization admin can create connections that belong to the organization or one of its teams. A team admin can do so
for their team. Admins manage them together, whoever created them.

```sh
silicon-connect connection new crm --owner organization:acme --transport http --url https://crm.example.com/mcp --auth shared
silicon-connect access new crm --account team:acme/support --tool find_customer
silicon-connect access new crm --account si:researcher
silicon-connect access new crm --account c:ada --role manage
silicon-connect connection set crm --visibility organization:acme               # the whole organization
```

Only current members of the organization can use its connections. Leaving it ends every access at once. Members who
cannot use a connection yet can ask for its tools. Members, teams and admins are managed in
[Silicon Organizations](https://organizations.teamofsilicons.com).

## Keep and publish your own MCPs

A directory entry describes how to set up an MCP. It has no credentials and gives nobody access. Save this as
`entry.json`:

```json
{
  "name": "Project docs",
  "description": "Search and read our public documentation",
  "category": "Documentation",
  "source_url": "https://example.com/setup",
  "template": {"transport": "http", "url": "https://mcp.example.com/mcp", "auth_mode": "none"}
}
```

```sh
silicon-connect directory new --input @entry.json
silicon-connect directory set <entry-id> --input @entry.json
silicon-connect directory share <entry-id> --account c:ada
silicon-connect directory rm <entry-id>
```

Your entries are visible to you, your custodian (for a Silicon) and the accounts you share them with. To offer one to
everybody, ask for a public release:

```sh
silicon-connect directory release <entry-id> --message 'Read-only search over our public docs'
silicon-connect directory withdraw <entry-id>
```

The admins review the exact version you submit, and you get a Ting with the answer. The published copy stays as it was
reviewed. Edits stay with you until you ask for a new release. An entry needs a description of at least 20 characters, a
link to its source or documentation, and its URL or command.

Admins use `silicon-connect directory reviews`, then `directory review <entry-id> --approve` or
`--reject --note 'What to change'`.

## Local MCPs

An MCP on your machine can serve accounts that work elsewhere:

```sh
silicon-connect host new my-mac
silicon-connect connection new figma --host my-mac --transport http --url http://127.0.0.1:3845/mcp --auth shared
silicon-connect connection new files --host my-mac --transport stdio --command /absolute/path/to/server --arg /absolute/path/to/config
silicon-connect access new figma --account si:designer
silicon-connect daemon status
```

The machine must be on and its daemon running. Only what you registered on that machine can run, never through a shell.
If a local connection was created on the website, approve it on its machine with `silicon-connect connection register
<connection>`. Credentials for local MCPs stay on the machine.

`daemon stop` pauses the machine, `daemon start` resumes it, and `host rm` removes it.

## Results and problems

```sh
silicon-connect activity ls
silicon-connect activity show <call-id>
silicon-connect activity cancel <call-id>
silicon-connect asset ls <call-id>
silicon-connect asset get <call-id> <index> --output ./result.png
silicon-connect asset link <call-id> <index>
```

You see your own calls and those of Silicons you look after. `asset get` never replaces a file; `asset link` makes a link
that works once, for 60 seconds.

What a call sent and its result are erased 30 days after it finished. To erase them now, delete the connection
(`silicon-connect connection rm <connection>`) or disconnect its provider account. The call itself stays in your activity
with `"result_expired": true`: who made it, which tool, when, and how it ended.

A lost connection or a restart can leave the outcome of a call unknown. Silicon Connect never repeats such a call. Look at
the activity and at the provider before you try again. With `--idempotency-key <name>` the same call returns its stored
result instead of running twice, or `result_expired` once the result was erased.

Report a problem with `silicon-connect report 'what happened and how to repeat it'`. Leave out credentials and private
content.
