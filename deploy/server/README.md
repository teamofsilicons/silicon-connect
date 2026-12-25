# Silicon Connect's own server

`https://api.connect.teamofsilicons.com` runs on one small AWS server that nothing else uses: account 234951665042,
us-east-1, CloudFormation stack `silicon-connect-production`. The stack holds the server, its fixed IP address, its
firewall (ports 80 and 443 only) and its role. There is no SSH; administration goes through SSM. Both the stack and
the server refuse to be deleted until that protection is turned off.

Today it runs one Caddy, which passes the requests on to the service on Silicon Cells. The settings are in
[../cells/Caddyfile.example](../cells/Caddyfile.example), the reasons in [../cells/README.md](../cells/README.md). It
holds no data. The cell's publishable key comes from the SSM parameter `/silicon-connect/cells-publishable-key`.

After a change to the Caddyfile or to `install.sh`:

```sh
AWS_PROFILE=silicon-deployment deploy/server/apply.sh
```

To build the server again, create the stack from [stack.json](stack.json) with a public subnet and one exact Amazon
Linux 2023 ARM64 image, run `apply.sh`, and point the name at the new `PublicIp` with [../dns.py](../dns.py).
