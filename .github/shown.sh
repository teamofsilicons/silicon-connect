#!/bin/bash
# Runs a command. If it fails, the lines that say why also appear on the run's page: .github/shown.sh COMMAND...
set -uo pipefail
output=$(mktemp)
"$@" 2>&1 | tee "$output"
status=${PIPESTATUS[0]}
if [ "$status" != 0 ]; then
  sed -E 's/\x1b\[[0-9;]*m//g' "$output" | grep -A1 -E '^(FAIL|error|Failed|again:|moved:)|panicked at|FAILED$|not within|^ +--> ' |
    grep -vE '^(--|error: (could not compile|test failed)|test result)' | awk '!seen[$0]++' | cut -c1-300 >"$output.short"
  # GitHub shows ten of these for a step.
  awk '{ line[NR] = $0 } END { each = int((NR + 8) / 9); for (n = 1; n <= NR && n <= 60; n++) printf "%s%s", line[n], (n % (each > 6 ? 6 : each) && n < NR ? "%0A" : "\n") }' \
    "$output.short" | head -9 | sed 's/^/::error::/'
fi
exit "$status"
