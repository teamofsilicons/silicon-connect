# Connect in pods

Last updated: 2026-12-29

A pod is one running copy of Connect's server in a small box. This folder shows that any copy can stop at any moment
without a loss. **Connect has run this way since 26 December 2026.**

## What runs

- One image, built from the [Dockerfile](../../Dockerfile): the server for ARM64 Linux and nothing else. No shell, not as
  administrator, and a disk that cannot be written.
- `serve` answers on port 8080 over plain HTTP; HTTPS ends in front of the pod. `migrate` prepares the database before a
  new version starts and may run any number of times. `move-data` copies the old SQLite database.
- All records are in PostgreSQL. Locks, timed work, waiting hosts and limits go through it too, so there is no Valkey and
  no S3.
- `/healthz` says that the program runs. `/readyz` says that its database answers, and 503 while the copy stops.
- [pod.yaml](../pod.yaml) says what the infrastructure must provide, [.env.example](../../.env.example) lists every setting.

## Try it on your own computer

You need Docker and `openssl`.

```sh
docker build -t connect:work .
deploy/pods/test.sh connect:work         # everything: two-copies.sh, then every API call with tests/pods/api.sh
deploy/pods/two-copies.sh connect:work   # moves made-up old data, then tests two copies
deploy/pods/measure.sh connect:work      # what one copy needs with a quarter of a processor and 128 MB
deploy/pods/large-move.sh connect:work   # how long a large database takes to move, and with how much memory
```

`two-copies.sh` prints one line for each point, with pass or fail. People, Accounts, Ting and the MCP servers are made up
([world.py](world.py)), and everything is removed at the end.

`.github/workflows/pod.yml` builds the image and runs `test.sh` with it, for every pull request and every push to
`staging`. An image that did not pass goes nowhere.

## Moving the data

`move-data --from FOLDER` reads `connect.sqlite` and copies every row of every table into PostgreSQL, exactly as it is
stored. Then it reads PostgreSQL back, compares the number of rows and a checksum of each table, and opens every record with
the key. Only when all of that is right does the copy stay; otherwise PostgreSQL is as before and the last line says why.

- It prints tables, numbers and kinds of records, never what is in them.
- It only reads the old folder. No file there changes, and it writes nothing to any disk.
- It works while the old server runs and does not block it. Only the server's `-wal` file cannot get shorter for
  that time.
- Running it again follows the old database, deletions included. If both are the same, nothing changes.
- **Run it before `migrate`, on a new, empty database.** It stops when there is anything in it that `move-data` did not put
  there, or once a server worked on it. There is no switch to force it.
- If the old server wrote something meanwhile, the last line says so: that is not in the copy.
- Not copied is what only running servers need: half-finished sign-ins at other services, limits, and who runs which call.

`CONNECT_MASTER_KEY` moves unchanged, because every record is encrypted with it. **Never start a server on a second copy of
the data:** saved sign-ins are renewed at Google and others before a call, and the old renewal key stops working then.

## Things that surprise people

- **One call can last ten minutes** and says nothing until its answer. The load balancer must keep a silent connection for
  at least 620 seconds, or it cuts such a call off.
- **Stopping can take as long.** After `SIGTERM` a copy takes no new work and lets running calls finish, for up to
  `CONNECT_STOP_SECONDS`, 590. A copy with nothing to do ends within seconds. Kubernetes must wait 600.
- **A copy may use 512 MB** although it needs little when nothing happens. A result can have 20 MB, and while it is saved or
  read it is in memory several times: encrypted, plain and as an answer. Several at once need that room.
- **PostgreSQL directly, not through a pooler** such as PgBouncer or RDS Proxy: Connect uses locks and `LISTEN`, which
  belong to one connection.
- **The pods call addresses that people enter.** Like today's server they must never reach the cloud's own address for
  credentials, `169.254.169.254`.
- **RDS has a certificate authority of its own.** Without `sslrootcert` in `DATABASE_URL` no copy starts.
- A lost `CONNECT_MASTER_KEY` loses every saved sign-in. A wrong one stops the start, before anything is changed.
- In `two-copies.sh` both copies share one network, so the second listens on 8081. In the cluster each has port 8080.
