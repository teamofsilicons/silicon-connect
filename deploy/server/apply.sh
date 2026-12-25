#!/bin/bash
# Installs or updates the public API address's proxy on Silicon Connect's own server, from the checked-out files.
#   AWS_PROFILE=silicon-deployment deploy/server/apply.sh
set -euo pipefail
cd "$(dirname "$0")"
export AWS_REGION=us-east-1 AWS_PAGER=
server=$(aws cloudformation describe-stacks --stack-name silicon-connect-production \
  --query "Stacks[0].Outputs[?OutputKey=='InstanceId'].OutputValue" --output text)
parameters=$(python3 - install.sh ../cells/Caddyfile.example <<'PY'
import base64, json, sys
script, caddyfile = (base64.b64encode(open(p, "rb").read()).decode() for p in sys.argv[1:])
print(json.dumps({"commands": [f"base64 -d <<< {script} > /root/install.sh", f"bash /root/install.sh {caddyfile}"], "executionTimeout": ["300"]}))
PY
)
command=$(aws ssm send-command --instance-ids "$server" --document-name AWS-RunShellScript \
  --comment "Silicon Connect proxy" --parameters "$parameters" --query Command.CommandId --output text)
aws ssm wait command-executed --command-id "$command" --instance-id "$server" || true
aws ssm get-command-invocation --command-id "$command" --instance-id "$server" \
  --query '[Status,StandardOutputContent,StandardErrorContent]' --output text | tail -40
test "$(aws ssm get-command-invocation --command-id "$command" --instance-id "$server" --query Status --output text)" = Success
