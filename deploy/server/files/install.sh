#!/bin/bash
# Runs on the server as root, from the folder apply.sh unpacks there: installs Caddy and the service. Safe to repeat.
set -euo pipefail
umask 022
cd "$(dirname "$0")"
VERSION=2.11.9
SHA256=5e377cff994fc9362a6fcf695c53f226cfca3a3ef85bd3a3687cf252d6310165

if [ "$(/usr/local/bin/caddy version 2>/dev/null | cut -d' ' -f1)" != "v$VERSION" ]; then
  work=$(mktemp -d); trap 'rm -rf "$work"' EXIT
  curl -fsSL --retry 5 -o "$work/caddy.tar.gz" \
    "https://github.com/caddyserver/caddy/releases/download/v$VERSION/caddy_${VERSION}_linux_arm64.tar.gz"
  echo "$SHA256  $work/caddy.tar.gz" | sha256sum -c -
  tar -xzf "$work/caddy.tar.gz" -C "$work" caddy
  install -m 0755 "$work/caddy" /usr/local/bin/caddy
fi
id -u caddy >/dev/null 2>&1 || useradd --system --user-group --home-dir /var/lib/caddy --shell /sbin/nologin caddy
install -d -m 0755 /etc/caddy

cat > /etc/systemd/system/caddy.service <<'UNIT'
[Unit]
Description=HTTPS for Silicon Connect
After=network-online.target
Wants=network-online.target

[Service]
Type=notify
User=caddy
Group=caddy
Environment=HOME=/var/lib/caddy
ExecStart=/usr/local/bin/caddy run --adapter caddyfile --config /etc/caddy/Caddyfile
ExecReload=/usr/local/bin/caddy reload --adapter caddyfile --config /etc/caddy/Caddyfile
Restart=always
RestartSec=3
StateDirectory=caddy
LimitNOFILE=65536
PrivateTmp=true
ProtectSystem=full
ProtectHome=true
NoNewPrivileges=true
AmbientCapabilities=CAP_NET_BIND_SERVICE

[Install]
WantedBy=multi-user.target
UNIT

id -u silicon-connect >/dev/null 2>&1 || useradd --system --user-group --home-dir /var/lib/silicon-connect --no-create-home --shell /sbin/nologin silicon-connect
install -d -m 0700 /etc/silicon-connect
install -m 0600 service.env bucket /etc/silicon-connect/
(umask 077; aws ssm get-parameter --region us-east-1 --name /silicon-connect/secrets --with-decryption \
  --query Parameter.Value --output text > /etc/silicon-connect/secrets.env.new)
grep -q '^CONNECT_MASTER_KEY=[0-9a-f]\{64\}$' /etc/silicon-connect/secrets.env.new
mv /etc/silicon-connect/secrets.env.new /etc/silicon-connect/secrets.env

read -r build sha256 < release
release=/opt/silicon-connect/$build
install -d -m 0755 "$release"
if [ ! -x "$release/silicon-connect-server" ]; then
  curl -fsSL --retry 5 -o "$release/download" \
    "https://github.com/teamofsilicons/silicon-connect/releases/download/server-$build/silicon-connect-server"
  echo "$sha256  $release/download" | sha256sum -c -
  chmod 0755 "$release/download"
  mv "$release/download" "$release/silicon-connect-server"
fi
ln -sfn "$release" /opt/silicon-connect/current
install -m 0755 backup.py /opt/silicon-connect/backup.py
install -m 0644 silicon-connect.service silicon-connect-backup.service silicon-connect-backup.timer /etc/systemd/system/

/usr/local/bin/caddy validate --adapter caddyfile --config Caddyfile
install -m 0644 Caddyfile /etc/caddy/Caddyfile
systemctl daemon-reload
systemctl enable --now silicon-connect-backup.timer
systemctl enable silicon-connect caddy
systemctl restart silicon-connect
for _ in $(seq 30); do curl -fsS -m 2 http://127.0.0.1:4380/health && break; sleep 1; done
curl -fsS -m 2 http://127.0.0.1:4380/health >/dev/null
systemctl reload-or-restart caddy
