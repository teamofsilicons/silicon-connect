#!/usr/bin/env bash
# Every API call against the image, running as two small copies on PostgreSQL. Needs only Docker.
#   bash tests/pods/api.sh                          builds the image first
#   IMAGE=connect-pods:tested bash tests/pods/api.sh   uses one that is there
# All containers share one network of their own, without the internet and without ports on this computer:
# the server only accepts plain http from 127.0.0.1. They are removed at the end, also after a failure.
set -euo pipefail
cd "$(dirname "$0")/../.."
name=connect-pods-api-$$
python=${PYTHON_IMAGE:-python:3-alpine}
postgres=$(sed -n 's/^ *image: *\(postgres:.*\)/\1/p' .github/workflows/server.yml | head -1)
work=$(mktemp -d)
remove() {
  docker ps -aq --filter "label=$name" | xargs docker rm -fv >/dev/null 2>&1 || true
  docker network rm "$name" >/dev/null 2>&1 || true
  if [ -n "${built:-}" ]; then docker rmi "$built" >/dev/null 2>&1 || true; fi
  rm -rf "$work"
}
trap remove EXIT

if [ -z "${IMAGE:-}" ]; then
  built=$name
  docker build -q -t "$name" . >/dev/null
  IMAGE=$name
fi
docker network create --internal "$name" >/dev/null

# The stand-ins, in the network that all the others join.
docker create --name "$name" --label "$name" --network "$name" "$python" python3 /tests/pods/neighbours.py --listen 0.0.0.0 >/dev/null
docker cp -q tests "$name":/tests
docker cp -q crates/server/src/main.rs "$name":/main.rs
docker start "$name" >/dev/null
docker exec "$name" python3 /tests/pods/neighbours.py --settings > "$work/settings"
echo "CONNECT_MASTER_KEY=$(od -An -tx1 -N32 /dev/urandom | tr -d ' \n')" >> "$work/settings"

copies=()
limits=(--label "$name" --network "container:$name" --env-file "$work/settings" --read-only --tmpfs /tmp
        --cap-drop ALL --security-opt no-new-privileges --cpus 0.25 --memory 128m --memory-swap 128m)
if docker run --rm --label "$name" "$IMAGE" migrate --help >/dev/null 2>&1; then
  ports="8081 8082"
  password=$(od -An -tx1 -N16 /dev/urandom | tr -d ' \n')
  docker run -d --name "$name-postgres" --label "$name" --network "container:$name" --tmpfs /var/lib/postgresql/data \
    -e POSTGRES_USER=connect -e POSTGRES_PASSWORD="$password" "$postgres" >/dev/null
  echo "DATABASE_URL=postgresql://connect:$password@127.0.0.1:5432/connect" >> "$work/settings"
  for _ in $(seq 60); do docker exec "$name-postgres" pg_isready -qh 127.0.0.1 -U connect && break; sleep 1; done
  docker run --rm "${limits[@]}" "$IMAGE" migrate
else
  echo "This image has no migrate yet: one copy with SQLite."
  ports="8081"
  echo "CONNECT_DATA_DIR=/data" >> "$work/settings"
  limits+=(--tmpfs /data:mode=1777)
fi
for port in $ports; do
  docker run -d --name "$name-$port" "${limits[@]}" -e CONNECT_BIND="127.0.0.1:$port" "$IMAGE" >/dev/null
  copies+=(--copy "http://127.0.0.1:$port")
done

result=0
docker exec "$name" python3 /tests/pods/api.py --routes /main.rs "${copies[@]}" || result=1

# What the copies went through, and that their logs name no secret and no crash.
for port in $ports; do
  docker logs "$name-$port" > "$work/log" 2>&1
  echo "Copy $port: $(docker inspect -f '{{.State.Status}}, out of memory: {{.State.OOMKilled}}' "$name-$port"), $(docker stats --no-stream --format '{{.MemUsage}}' "$name-$port"), $(wc -l < "$work/log") log lines"
  [ "$(docker inspect -f '{{.State.Running}} {{.State.OOMKilled}}' "$name-$port")" = "true false" ] || { echo "FAIL  copy $port did not survive"; result=1; }
  if grep -Eq "went wrong inside the program|panicked at" "$work/log"; then
    echo "FAIL  copy $port crashed inside: $(grep -Eo '"place":"[^"]*"|panicked at [^ ]*' "$work/log" | sort | uniq -c | tr '\n' ' ')"
    result=1
  fi
  sed -nE 's/^(CONNECT_MASTER_KEY|CONNECT_APP_SECRET|CONNECT_ACCOUNTS_WEBHOOK_SECRET|DATABASE_URL)=//p' "$work/settings" > "$work/secrets"
  printf '%s\n' fixture-owner-token provider_fixture_ provider_refresh_fixture_ mph_ mpd_ >> "$work/secrets"
  if grep -qFf "$work/secrets" "$work/log"; then echo "FAIL  the log of copy $port has a secret in it"; result=1; fi
  echo "Problems it logged: $(sed -nE 's/.*"level":"(ERROR|WARN)".*"message":"([^"]*)".*/\1 \2/p' "$work/log" | sort | uniq -c | tr '\n' ';')"
done
exit $result
