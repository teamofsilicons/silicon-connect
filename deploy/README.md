# How Silicon Connect goes live

Last updated: 2026-12-29

One merge of `staging` into `main` releases everything: first the backend, then the website, then the command for
people's computers. `.github/workflows/backend.yml` does it.

| Part | Runs on | How a new version goes live with the release | Guide |
|---|---|---|---|
| Website, `web` | Vercel | When the new backend answers, the branch `website` moves to the released commit, and Vercel builds only that branch | [vercel.md](vercel.md) |
| Backend, `crates/server` | Pods in our cluster on AWS, with PostgreSQL | The image that `staging` built and tested | [silicon-infrastructure](https://github.com/teamofsilicons/silicon-infrastructure/blob/main/DEPLOYS.md) |
| Command, `crates/cli` | People's computers, from Silicon Apps | Only when its version is new. The files that `staging` built and checked | [scripts](../scripts/README.md) |

## How it works

- **Merge into `staging`:** every test runs, and the image and new packages are stored. Nothing is live yet.
- **Merge `staging` into `main`:** this is only possible when everything passed on `staging`. `migrate` prepares the
  database, then new pods replace the old ones without a gap. The release watches the backend for 15 minutes; if it
  fails, the backend and the website go back.
- The repository's variable `SILICON_DEPLOYS` must be `on`, and for the command also `SILICON_PACKAGES`. With `images`,
  `main` releases nothing.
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
- The new backend must work with the website of the release before, because it is live first.
