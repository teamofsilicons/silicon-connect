#!/bin/bash
# The move, with old data made by the very program that runs live: deploy/pods/from-live.sh IMAGE
# That program runs on the server's own Linux with its own setting names, and the server's own backup.py saves the data.
# Then it is moved from the folder of the stopped server, and from the unpacked backup, which is one file alone.
set -euo pipefail

# What runs live: the build and its SHA-256, from the notes of its GitHub release.
LIVE="58361484d57c 953144b95d10f3da4339ebb642096a572cd67dbb8dc5b5dadfd0161be13d0c51"

. "$(dirname "$0")/lib.sh"
LINUX=public.ecr.aws/amazonlinux/amazonlinux:2023@sha256:9e9af0f7601231ecd771b27e649d6a6e857f3b527d269950c648cc5eaf4cfa1f
files() { docker exec $N-world sh -c "cd $1 && find . -maxdepth 1 -type f -exec sha256sum {} +"; }

live() {
  curl -fsSL --retry 3 -o "$WORK/live" "https://github.com/teamofsilicons/silicon-connect/releases/download/server-${LIVE% *}/silicon-connect-server"
  docker exec -i $N-world sha256sum <"$WORK/live" | grep -q "^${LIVE#* } "
  chmod 755 "$WORK/live"
  docker run -d --name $N-old --network container:$N-world --user 65532 -v "$WORK/live:/live:ro" -v $N-data:/data \
    -e CONNECT_MASTER_KEY="$KEY" -e CONNECT_APP_SECRET=sa_app_connect_fixture_secret_not_real \
    -e CONNECT_ACCOUNTS_WEBHOOK_SECRET=whsec_made_up_for_two_copies -e CONNECT_ALLOWED_UPSTREAM_ORIGINS=http://127.0.0.1:9002 \
    -e CONNECT_DATA_DIR=/data -e CONNECT_BIND=0.0.0.0:8080 -e CONNECT_APP_ID=silicon-connect \
    -e CONNECT_PUBLIC_URL=http://127.0.0.1:8080 -e CONNECT_WEB_URL=http://127.0.0.1:4381 -e ACCOUNTS_URL=http://127.0.0.1:9001 \
    -e CONNECT_TING_URL=http://127.0.0.1:9003 -e CONNECT_ORGANIZATIONS_URL=http://127.0.0.1:9003 \
    -e CONNECT_CONTACTS_URL=http://127.0.0.1:9003 $LINUX /live >/dev/null
  answers 8080 /health
  check old
}
save() { # save NAME: runs backup.py with a made-up "aws" that puts the file into /data/NAME instead of into a bucket
  docker exec $N-world sh -ec '
    mkdir -p /etc/silicon-connect /data/$0; echo made-up >/etc/silicon-connect/bucket
    printf "#!/bin/sh\ncp \"\$4\" /data/$0/connect.sqlite.gz\n" >/usr/local/bin/aws; chmod +x /usr/local/bin/aws
    python3 /connect/deploy/server/files/backup.py /data/connect.sqlite
    gunzip /data/$0/connect.sqlite.gz; chown -R 65532 /data/$0' $1
  [ "$(docker exec $N-world ls /data/$1)" = connect.sqlite ]
}
backup() {
  save hourly
  tool $IMAGE move-data --from /data/hourly --check
  docker stop -t 45 $N-old >/dev/null
  save last
}
move() { # move NAME FOLDER: into a new, empty database
  local before; before=$(files $2)
  docker exec $N-db psql -q -U postgres connect -c 'DROP SCHEMA IF EXISTS connect CASCADE'
  tool $IMAGE move-data --from $2 --check
  tool "${PG[@]}" $IMAGE move-data --from $2 | tee "$WORK/$1"
  grep -q "now holds exactly the same" "$WORK/$1"
  grep -Eq "^  confirmation +3$" "$WORK/$1"
  [ "$(files $2)" = "$before" ] || { echo "the old folder changed"; return 1; }
}
last_backup() {
  move backup /data/last
  diff "$WORK/folder" "$WORK/backup" || { echo "the backup does not hold the same as the folder"; return 1; }
}
serve() { tool "${PG[@]}" $IMAGE migrate; copy 1; answers 8080 /readyz; check moved 1; }

start_around
docker cp deploy/server $N-world:/connect/deploy/ >/dev/null 2>&1
point "The live program ${LIVE%% *} makes the old data, with a question that waits" live
point "Its backup.py saves the data, while it runs and after it stopped" backup
point "move-data moves the folder of the stopped server" move folder /data
point "move-data moves the unpacked last backup, one file alone, and both are the same" last_backup
point "From the backup everything is there, saved sign-ins work, and the question gets its answer once" serve
if [ $failed = 1 ]; then for c in old 1; do echo "--- $c"; docker logs $N-$c 2>&1 | tail -15 | cut -c1-400; done; fi
exit $failed
