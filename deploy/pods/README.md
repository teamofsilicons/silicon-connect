# Connect in pods

Last updated: 2026-12-26

A pod is one running copy of Connect's server in a small box. This folder shows that any copy can stop at any moment
without a loss, and how the data of today's server gets into PostgreSQL. **Nothing here is live yet.** Today's server is
described in [../server](../server/README.md).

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

1. Create a new, empty database. Not the one from the practice.
2. Stop the old server: `systemctl stop silicon-connect silicon-connect-backup.timer`. From here people wait.
3. On the old server, run `move-data`. It ends with "PostgreSQL now holds exactly the same".
4. In the cluster, with the same `CONNECT_MASTER_KEY`: `migrate`, then start the pods.
5. Sign in, look at the connections, call a tool that needs a saved sign-in. Then change the address.

**Going back.** The old file is as it was. Before step 5 is finished, start the old server again. After people used the new
one, what they did since is only in PostgreSQL, and a sign-in that was renewed there may have to be done again: fix
forward if you can.

### On the old server

As root in an SSM session. First put Amazon's public list for RDS
(`https://truststore.pki.rds.amazonaws.com/global/global-bundle.pem`) at `/certificates/rds.pem`, as in every pod. Then the
same `DATABASE_URL` works here, ending in `?sslmode=verify-full&sslrootcert=/certificates/rds.pem`.

The program is the release that `.github/workflows/server.yml` publishes: it is started on Amazon Linux 2023 there, which
this server runs. Do not take `/server` out of the image. It is made for Debian 13 and needs a newer glibc.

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
- **PostgreSQL directly, not through a pooler** such as PgBouncer or RDS Proxy: Connect uses locks and `LISTEN`, which
  belong to one connection.
- **The pods call addresses that people enter.** Like today's server they must never reach the cloud's own address for
  credentials, `169.254.169.254`.
- **RDS has a certificate authority of its own.** Without `sslrootcert` in `DATABASE_URL` no copy starts.
- A lost `CONNECT_MASTER_KEY` loses every saved sign-in. A wrong one stops the start, before anything is changed.
- In `two-copies.sh` both copies share one network, so the second listens on 8081. In the cluster each has port 8080.
