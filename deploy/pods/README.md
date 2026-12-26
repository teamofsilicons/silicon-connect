# Connect in pods

Last updated: 2026-12-27

A pod is one running copy of Connect's server in a small box. This folder shows that any copy can stop at any moment
without a loss, and how the data of the old server got into PostgreSQL. **Connect has run this way since 26 December 2026.**
The parts about the old server and the move stay as a record.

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
deploy/pods/from-live.sh connect:work    # the move, with old data made by the program that runs live
deploy/pods/measure.sh connect:work      # what one copy needs with a quarter of a processor and 128 MB
deploy/pods/large-move.sh connect:work   # how long a large database takes to move, and with how much memory
```

`two-copies.sh` prints one line for each point, with pass or fail. People, Accounts, Ting and the MCP servers are made up
([world.py](world.py)), and everything is removed at the end.

`.github/workflows/pod.yml` builds the image and runs `test.sh` with it, for every pull request and every push to `main`
that changes the backend. An image that did not pass goes nowhere.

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

`CONNECT_MASTER_KEY` moves unchanged, because every record is encrypted with it.

### Practice

1. **The data.** On the old server, where the file and the key already are, run `move-data --check`. It needs no PostgreSQL
   and tells you whether everything can be moved. Then run it with the address of a throwaway PostgreSQL database.
   **Never start a server on that copy.** Saved sign-ins are renewed at Google and others before a call, and the old
   renewal key stops working then: one call from a copy could sign a real person out. A server also sends waiting Tings
   and mails as soon as it starts. Without the key nobody can read the copy. Delete it when you are done.
2. **The pods** practise with a `CONNECT_MASTER_KEY` of their own, an empty database, made-up data, stand-ins for the other
   services, and a `POSTMARK_SERVER_TOKEN` that is not real.

### The real move

`move-data` runs wherever the key and the new database can be reached: as a job from the image, with the unpacked backup
mounted, or on the old server.

1. Create a new, empty database. Not the one from the practice.
2. On the old server, as root: `systemctl stop silicon-connect-backup.timer silicon-connect`. From here people wait, and
   nobody may start it again.
3. **Then make the last backup:** `systemctl start silicon-connect-backup`. It is done when the command returns, and
   `journalctl -u silicon-connect-backup` names the file. An older, hourly one lacks what people did since.
4. Unpack that backup as `connect.sqlite` into an empty folder. It is one file and needs no other.
5. Run `move-data --from FOLDER` with the same `CONNECT_MASTER_KEY` as before. It ends with "PostgreSQL now holds exactly
   the same". Delete the unpacked file.
6. `migrate`, then start the pods, all with that key.
7. Sign in, look at the connections, call a tool that needs a saved sign-in. Then change the address.

A call that waits for somebody's confirmation goes on waiting, and its answer sends it once. A call that still ran when
the old server stopped ends as "unknown" and is never sent again.

**Going back.** The old file is as it was. Before the pods start, start the old server again. After that, what people did
is only in PostgreSQL, and a sign-in that was renewed there may have to be done again: fix forward if you can.

**Old backups must be gone within 40 days,** as the [privacy page](../../web/app/privacy/page.tsx) promises. The bucket
deletes each one by itself. Whoever removes the old server also deletes its disk, its snapshots and every copy made for
the move, in time. The page has to say what is true for the backups of the new database.

### On the old server

As root in an SSM session. First put Amazon's public list for RDS
(`https://truststore.pki.rds.amazonaws.com/global/global-bundle.pem`) at `/certificates/rds.pem`, as in every pod. Then the
same `DATABASE_URL` works here, ending in `?sslmode=verify-full&sslrootcert=/certificates/rds.pem`.

The program is the release that `.github/workflows/server.yml` publishes when somebody starts it on `main`. It is tried
there on Amazon Linux 2023, which this server runs. Do not take `/server` out of the image: it is made for Debian 13 and
needs a newer glibc.

```sh
read -rs DATABASE_URL && export DATABASE_URL      # typed or pasted, so it is in no history and no file
move() {
  systemd-run --quiet --wait --pipe --collect --uid silicon-connect --gid silicon-connect \
    -p EnvironmentFile=/etc/silicon-connect/secrets.env -p ProtectSystem=strict -p PrivateTmp=yes \
    -E DATABASE_URL \
    /opt/silicon-connect/move/silicon-connect-server move-data --from /var/lib/silicon-connect "$@"
}
move --check
move
```

The values travel encrypted as they are stored, inside a TLS connection whose certificate is checked.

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
