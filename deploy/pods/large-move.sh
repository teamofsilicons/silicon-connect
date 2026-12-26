#!/bin/bash
# How long move-data takes for a large database, and with how much memory: deploy/pods/large-move.sh IMAGE
# 60,000 small records and 8 results of 20 MB, the largest there can be. It ends with an error if 256 MB are not enough.
set -euo pipefail
. "$(dirname "$0")/lib.sh"
timed() { # timed TEXT COMMAND...
  local text=$1 begin; shift
  begin=$(date +%s)
  if "$@" >"$WORK/out" 2>&1; then echo "$text: $(($(date +%s) - begin)) s. $(tail -1 "$WORK/out")"
  else echo "$text: FAILED, exit $?. $(tail -1 "$WORK/out" | cut -c1-300)"; return 1; fi
}
move() { tool "${PG[@]}" $IMAGE move-data --from /data "$@"; }

start_around
docker run -d --name $N-old "${POD[@]}" --tmpfs /tmp "${SETTINGS[@]}" -v $N-data:/data -e CONNECT_DATA_DIR=/data $IMAGE serve >/dev/null
answers 8080 /health
docker stop -t 20 $N-old >/dev/null
docker exec $N-world python3 /connect/deploy/pods/large.py "$KEY"
for MEMORY in 128m 192m; do timed "Check with $MEMORY" move --check || true; done
MEMORY=256m
timed "Check with $MEMORY" move --check
timed "Move with $MEMORY" move
timed "Again with $MEMORY" move
timed "migrate with $MEMORY" tool "${PG[@]}" $IMAGE migrate
