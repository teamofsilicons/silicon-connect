# How Silicon Connect goes live

Last updated: 2026-12-26

Silicon Connect runs in two places. A merge to `main` updates neither of them.

| Part | Runs on | How a new version goes live | Guide |
|---|---|---|---|
| Website, `web` | Vercel | By hand, until the data has moved (`web/vercel.json`) | [vercel.md](vercel.md) |
| Backend, `crates/server` | Its own small AWS server | By hand, with `server/apply.sh` | [server/README.md](server/README.md) |

People get the `silicon-connect` command from Silicon Apps; [scripts](../scripts/README.md) explains its releases.

## How it works

**Until the data has moved, `main` is the version for the pods** ([pods/README.md](pods/README.md)), and the server still
runs the version at the tag `before-pods`. An urgent fix for the server starts from that tag. Never put a program from
`main` on it.

- **Backend:** somebody starts `.github/workflows/server.yml`, which tests it and publishes the program as a GitHub
  release. Nothing is live yet. Somebody puts the build and its SHA-256 in `server/files/release` and runs
  `server/apply.sh`. That sends the `server/files` folder to the server through AWS SSM, and `install.sh` there downloads
  the program, checks it and restarts the service.
- **On the server:** Caddy answers HTTPS and passes requests to the service, which systemd keeps running. A timer copies
  the database to S3 every hour (`backup.py`).
- **DNS:** `dns.py` changes one record of Silicon Connect and keeps the rest of the zone. Without `--apply` it only shows
  the plan.
- `server/stack.json` is the CloudFormation stack with the server, its fixed address and the backup bucket.

## Check a change

```sh
python3 -m json.tool deploy/server/stack.json > /dev/null
caddy validate --adapter caddyfile --config deploy/server/files/Caddyfile
```

There is no copy of production to try a change on. Try the service itself with `python3 tests/e2e/serve.py`.

## Settings, addresses and data

Public settings are in `server/files/service.env`, the address it answers on in `server/files/Caddyfile`, and the
website's settings in Vercel. Secrets are in AWS SSM and Vercel, never here. All data is on the server; its guide
explains backup and restore.

## Things that surprise people

- Database changes run when the service starts. Never go back to an older program after one: fix forward, or restore a
  backup.
- The service refuses to start without a database, so a lost disk cannot turn into an empty Connect.
- `dns.py` needs a `silicon-write` checkout next to this one, and the DNS company replaces the whole zone on every write:
  never run two such changes at once.
- A change of the backend and the website that belong together: put the backend live first.
