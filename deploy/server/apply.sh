#!/bin/bash
# Installs or updates Silicon Connect on its own server, from the checked-out files.
#   AWS_PROFILE=silicon-deployment deploy/server/apply.sh
set -euo pipefail
cd "$(dirname "$0")"
export AWS_REGION=us-east-1 AWS_PAGER=
output() {
  aws cloudformation describe-stacks --stack-name silicon-connect-production \
    --query "Stacks[0].Outputs[?OutputKey=='$1'].OutputValue" --output text
}
server=$(output InstanceId)
work=$(mktemp -d); trap 'rm -rf "$work"' EXIT
cp files/* "$work"
output BackupBucket > "$work/bucket"
parameters=$(COPYFILE_DISABLE=1 tar --no-xattrs -czf - -C "$work" . | python3 -c '
import base64, json, sys
files = base64.b64encode(sys.stdin.buffer.read()).decode()
print(json.dumps({"commands": ["set -eu", "umask 077", "rm -rf /root/connect", "mkdir /root/connect",
    f"base64 -d <<< {files} | tar -xz -C /root/connect", "bash /root/connect/install.sh"], "executionTimeout": ["600"]}))')
command=$(aws ssm send-command --instance-ids "$server" --document-name AWS-RunShellScript \
  --comment "Silicon Connect" --parameters "$parameters" --query Command.CommandId --output text)
aws ssm wait command-executed --command-id "$command" --instance-id "$server" || true
aws ssm get-command-invocation --command-id "$command" --instance-id "$server" \
  --query '[Status,StandardOutputContent,StandardErrorContent]' --output text | tail -40
test "$(aws ssm get-command-invocation --command-id "$command" --instance-id "$server" --query Status --output text)" = Success
