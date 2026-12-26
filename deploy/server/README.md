# Silicon Connect's own server

Last updated: 2026-12-26

`https://backend.connect.teamofsilicons.com` runs on one small AWS server that nothing else uses: account 234951665042,
us-east-1, CloudFormation stack `silicon-connect-production` ([stack.json](stack.json)). It has a fixed IP address, only
ports 80 and 443 are open, and there is no SSH: administration goes through SSM. AWS refuses to delete the stack or the
server until that protection is turned off.

Caddy answers HTTPS and passes requests to the service, which keeps everything in
`/var/lib/silicon-connect/connect.sqlite`. [files](files) is all that is installed.

## Deploy

1. The `Build the server` workflow tests every backend change on `main` and publishes the program as a GitHub release.
   Put the line it prints, the build and its SHA-256, in [files/release](files/release).
2. `AWS_PROFILE=silicon-deployment deploy/server/apply.sh`

The server downloads that program, checks its SHA-256 and restarts. Requests wait for the
few seconds this takes. The same command applies any other change in `files`. Public settings are in
[files/service.env](files/service.env). The secrets are environment lines in the SSM parameter `/silicon-connect/secrets`:
`CONNECT_MASTER_KEY`, `CONNECT_APP_SECRET` and `CONNECT_ACCOUNTS_WEBHOOK_SECRET`.

Database changes run when the service starts, so never go back to an older version after one: restore a backup made
before it, or fix forward.

## Backup and restore

`archive/` in the same bucket holds the last copy of the database from Silicon Cells and never expires.

Every hour the database is copied, checked and stored in the stack's bucket under `backups/`, and kept for 30 days. The
records in it are encrypted: a backup is useless without `CONNECT_MASTER_KEY`, so keep a private copy of that key
elsewhere. `systemctl start silicon-connect-backup` makes one now.

To restore, on the server as root:

```sh
systemctl stop silicon-connect
aws s3 cp s3://$(cat /etc/silicon-connect/bucket)/backups/<time>.sqlite.gz /root/restore.gz && gunzip /root/restore.gz
cd /var/lib/silicon-connect && mkdir -m 0700 /root/before-restore && mv connect.sqlite* /root/before-restore/
install -m 0600 -o silicon-connect -g silicon-connect /root/restore connect.sqlite
systemctl start silicon-connect
```

The service never starts without a database, so that a lost disk cannot turn into an empty Connect. To build the server
again, create the stack with a public subnet and one exact Amazon Linux 2023 ARM64 image, put a backup in place, run
`apply.sh`, and point the name at the new `PublicIp` with [../dns.py](../dns.py).

## Things that surprise people

- `apply.sh` installs what is in your checkout, not what is on `main`. Use a clean checkout of `main`.
- The program comes from the GitHub release named in `files/release`. `apply.sh` never builds anything.
- The service cannot reach the server's own AWS credentials, because it calls addresses that people enter.
