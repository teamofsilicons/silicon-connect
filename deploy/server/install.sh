#!/bin/bash
# Runs on the server as root, through SSM: installs Caddy once, then the API's proxy settings. Safe to repeat.
#   $1  Caddyfile, base64
set -euo pipefail
umask 022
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

key=$(aws ssm get-parameter --region us-east-1 --name /silicon-connect/cells-publishable-key --with-decryption --query Parameter.Value --output text)
(umask 077; printf 'CELLS_CONNECT_HOST=silicon-connect.cells.teamofsilicons.com\nCELLS_CONNECT_PUBLISHABLE_KEY=%s\n' "$key" > /etc/caddy/edge.env)
base64 -d <<< "$1" > /etc/caddy/Caddyfile.new
(set -a; . /etc/caddy/edge.env; set +a; /usr/local/bin/caddy validate --adapter caddyfile --config /etc/caddy/Caddyfile.new)
mv /etc/caddy/Caddyfile.new /etc/caddy/Caddyfile

cat > /etc/systemd/system/caddy.service <<'UNIT'
[Unit]
Description=Silicon Connect's public HTTPS address
After=network-online.target
Wants=network-online.target

[Service]
Type=notify
User=caddy
Group=caddy
EnvironmentFile=/etc/caddy/edge.env
Environment=HOME=/var/lib/caddy
ExecStart=/usr/local/bin/caddy run --adapter caddyfile --config /etc/caddy/Caddyfile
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
systemctl daemon-reload
systemctl enable caddy
systemctl restart caddy
systemctl is-active caddy
