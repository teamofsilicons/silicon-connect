# How Silicon Connect goes live

Last updated: 2026-12-27

Silicon Connect runs in two places. A merge to `main` updates neither of them.

| Part | Runs on | How a new version goes live | Guide |
|---|---|---|---|
| Website, `web` | Vercel | By hand, because `web/vercel.json` switches builds of `main` off | [vercel.md](vercel.md) |
| Backend, `crates/server` | Pods in our cluster on AWS, with PostgreSQL | By hand, with the image that `main` built | [silicon-infrastructure](https://github.com/teamofsilicons/silicon-infrastructure/blob/main/DEPLOYS.md) |

People get the `silicon-connect` command from Silicon Apps; [scripts](../scripts/README.md) explains its releases.

## How it works

- **Build:** every push to `main` runs `.github/workflows/backend.yml`, which tests the backend, builds its image and
  uploads it. Nothing is live yet.
- **Go live:** somebody names that image in silicon-infrastructure. `migrate` prepares the database, then new pods replace
  the old ones without a gap.
- [pod.yaml](pod.yaml) says what the infrastructure must provide, and [pods/README.md](pods/README.md) how the pods behave
  and how to try them on your own computer.
- `dns.py` changes one record of Silicon Connect and keeps the rest of the zone. Without `--apply` it only shows the plan.

## Settings and data

[pod.yaml](pod.yaml) lists the backend's settings and secrets by name. The settings' values are in silicon-infrastructure,
the website's in Vercel, and secrets only in the secret stores of both, never here. All data is in PostgreSQL.

## The old server

Until 26 December 2026 the backend ran on a server of its own, with SQLite. That server is gone. `server/` still has its
files, because `pods/from-live.sh` uses them to test the move of old data. Nothing there goes live any more.

## Things that surprise people

- `migrate` changes the database before a new version starts. Before going back to an older one, check that it can work
  with the changed tables.
- `dns.py` needs a `silicon-write` checkout next to this one, and the DNS company replaces the whole zone on every write:
  never run two such changes at once.
- A change of the backend and the website that belong together: put the backend live first.
