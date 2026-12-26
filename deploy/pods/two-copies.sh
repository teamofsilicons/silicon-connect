#!/bin/bash
# The proof that Connect runs as two copies that keep nothing for themselves, and that old data moves without a loss.
#   deploy/pods/two-copies.sh               builds the image first
#   MEMORY=128m deploy/pods/two-copies.sh IMAGE
# One line for each point, with pass or fail. It needs Docker, openssl and nothing else.
set -euo pipefail
. "$(dirname "$0")/lib.sh"

failed=0
point() { # point TEXT COMMAND...
  local text=$1 begin=$SECONDS; shift
  # In the background, because bash forgets "stop at the first error" inside an "if".
  (set -e; "$@") >"$WORK/out" 2>&1 &
  if wait $!; then echo "pass  $text ($((SECONDS - begin)) s)"
  else echo "FAIL  $text ($((SECONDS - begin)) s)"; tail -15 "$WORK/out" | cut -c1-600; failed=1; fi
}
files() { docker exec $N-world sh -c 'cd /data && sha256sum *'; }

old_server() {
  docker run -d --name $N-old "${POD[@]}" --tmpfs /tmp "${SETTINGS[@]}" -v $N-data:/data -e CONNECT_DATA_DIR=/data $IMAGE serve >/dev/null
  answers 8080 /health
  check old
}
practice() { # while the old server runs
  local before; before=$(files | grep 'connect.sqlite$')
  tool $IMAGE move-data --from /data --check | tee "$WORK/checked"
  [ "$(files | grep 'connect.sqlite$')" = "$before" ]
  answers 8080 /health
}
move() {
  docker stop -t 30 $N-old >/dev/null
  local before; before=$(files)
  if tool "${PG[@]}" -e DATABASE_URL="${DATABASE%&*}" $IMAGE move-data --from /data; then echo "it trusted an unknown certificate"; return 1; fi
  tool "${PG[@]}" $IMAGE move-data --from /data | tee "$WORK/moved"
  tool "${PG[@]}" $IMAGE move-data --from /data | grep "Nothing was changed"
  [ "$(files)" = "$before" ] || { echo "the old folder changed"; return 1; }
  if grep -q "$KEY\|made-up\|fixture-owner-token\|ada" "$WORK/moved"; then echo "it printed something private"; return 1; fi
  tool "${PG[@]}" $IMAGE migrate
}
start_both() { answers 8080 /readyz; answers 8081 /readyz; }
begin_both() { copy 1; copy 2; start_both; }
stop_one() {
  check stopping & local steps=$!
  until docker exec $N-world test -e /tmp/go; do kill -0 $steps 2>/dev/null || { wait $steps; return 1; }; sleep 0.2; done
  docker kill -s TERM $N-1 >/dev/null
  wait $steps
  [ "$(timeout_wait $N-1 10)" = 0 ] || { echo "copy 1 did not end well after its last call"; return 1; }
}
# timeout_wait CONTAINER SECONDS: prints how it ended.
timeout_wait() {
  for _ in $(seq $(($2 * 5))); do
    [ "$(docker inspect -f '{{.State.Running}}' $1)" = false ] && { docker inspect -f '{{.State.ExitCode}}' $1; return; }
    sleep 0.2
  done
  echo "still running"
}
begin_again() {
  docker kill -s TERM $N-2 >/dev/null
  [ "$(timeout_wait $N-2 10)" = 0 ] || { echo "a copy with nothing to do did not end within 10 seconds"; return 1; }
  docker start $N-1 $N-2 >/dev/null
  start_both
  check again
}
too_late() {
  if tool "${PG[@]}" $IMAGE move-data --from /data >"$WORK/late" 2>&1; then echo "it copied old data over newer data"; return 1; fi
  cat "$WORK/late"; grep -q "A server already worked" "$WORK/late"
}

start_around
point "The server of today works with SQLite" old_server
point "move-data --check reads its data while it runs, and leaves no trace" practice
point "move-data copies everything over TLS, twice, then migrate" move
point "Two copies start with a read-only disk and ${MEMORY:-256m} of memory" begin_both
point "Everything is there after the move, and saved sign-ins work" check moved
point "1. What copy 1 saves, copy 2 reads at once. Sign-ins too" check shared
point "2. A host on copy 1 gets a job of copy 2, and copy 2 cancels a call on copy 1" check live
point "3. Work on a timer happens once" check once
point "4. Copy 1 stops during requests and a call of 20 seconds: none fails" stop_one
point "5. Both start again with nothing kept, and everything is there" begin_again
point "move-data refuses once a server worked on the new database" too_late
echo "Image: $(docker image inspect -f '{{.Size}}' $IMAGE | awk '{printf "%.0f MB", $1 / 1e6}'), idle memory: $(docker stats --no-stream --format '{{.MemUsage}}' $N-1 $N-2 | cut -d/ -f1 | xargs | sed 's/ / and /')"
if [ $failed = 1 ]; then for c in old 1 2; do echo "--- $c"; docker logs $N-$c 2>&1 | tail -15 | cut -c1-400; done; fi
exit $failed
