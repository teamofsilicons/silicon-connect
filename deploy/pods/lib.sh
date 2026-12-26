# For two-copies.sh and measure.sh: a database with TLS, made-up neighbours, and copies of the image.
# Everything has a name of its own and is removed at the end, also after a failure.
cd "$(dirname "${BASH_SOURCE[0]}")/../.."
N=connect-pods-$$
WORK=$(mktemp -d)
MEMORY=${MEMORY:-512m}  # memory_limit in deploy/pod.yaml
POSTGRES=postgres:18-alpine@sha256:8b91ad9fee480dd9c050dd82285299bd6922db2a7cf19afb00fdb936ec561ce5
PYTHON=python:3.13-alpine@sha256:2dafa4c95926379dcc636436837cce19e084c7c42cf65f141e011529febca06e
cleanup() {
  docker rm -fv $N-1 $N-2 $N-old $N-tool $N-world $N-db >/dev/null 2>&1
  docker volume rm $N-tls $N-data >/dev/null 2>&1
  docker network rm $N >/dev/null 2>&1
  rm -rf "$WORK"
}
trap cleanup EXIT
trap 'exit 130' INT TERM

# The first argument or IMAGE names a finished image. Without it, this builds one; Docker keeps the libraries.
IMAGE=${1:-${IMAGE:-}}
if [ -z "$IMAGE" ]; then
  IMAGE=connect-pods:work
  docker build --build-arg CARGO_BUILD_JOBS="${CARGO_BUILD_JOBS:-4}" --build-arg CONNECT_BUILD_REVISION="${CONNECT_BUILD_REVISION:-unknown}" -t $IMAGE . >"$WORK/build.log" 2>&1 ||
    { tail -50 "$WORK/build.log"; exit 1; }
fi

KEY=$(openssl rand -hex 32)
DATABASE="postgresql://connect:made-up@db.connect.test:5432/connect?sslmode=verify-full&sslrootcert=/certificates/rds.pem"
SETTINGS=(-e CONNECT_MASTER_KEY="$KEY" -e CONNECT_APP_SECRET=sa_app_connect_fixture_secret_not_real
  -e CONNECT_ACCOUNTS_WEBHOOK_SECRET=whsec_made_up_for_two_copies -e CONNECT_ALLOWED_UPSTREAM_ORIGINS=http://127.0.0.1:9002
  -e SILICON_CONNECT_BACKEND_URL=http://127.0.0.1:8080 -e SILICON_CONNECT_URL=http://127.0.0.1:4381
  -e SILICON_ACCOUNTS_BACKEND_URL=http://127.0.0.1:9001 -e SILICON_TING_BACKEND_URL=http://127.0.0.1:9003
  -e SILICON_ORGANIZATIONS_BACKEND_URL=http://127.0.0.1:9003 -e SILICON_CONTACTS_BACKEND_URL=http://127.0.0.1:9003)
POD=(--network container:$N-world --read-only --cap-drop ALL --security-opt no-new-privileges)
PG=(-e DATABASE_URL="$DATABASE" -v $N-tls:/certificates:ro)

# The database's own certificate authority, as at AWS RDS, and a user who is no superuser.
certificates() {
  openssl req -x509 -newkey rsa:2048 -nodes -days 2 -subj "/CN=Made-up authority" -keyout ca.key -out rds.pem
  openssl req -newkey rsa:2048 -nodes -subj "/CN=db.connect.test" -keyout server.key -out server.csr
  printf 'subjectAltName=DNS:db.connect.test\n' >names
  openssl x509 -req -in server.csr -CA rds.pem -CAkey ca.key -CAcreateserial -days 2 -extfile names -out server.pem
}
start_around() {
  (mkdir "$WORK/tls" && cd "$WORK/tls" && certificates) >"$WORK/openssl.log" 2>&1 || { cat "$WORK/openssl.log"; return 1; }
  docker network create --internal $N >/dev/null  # nothing here can reach a real service
  docker run -d --name $N-world --network $N -v $N-tls:/tls -v $N-data:/data $PYTHON sleep 3600 >/dev/null
  docker cp "$WORK/tls/." $N-world:/tls >/dev/null 2>&1
  docker exec $N-world sh -c 'chmod 644 /tls/*.pem; chown 65532 /data; mkdir -p /connect/tests /connect/deploy'
  docker cp tests/e2e $N-world:/connect/tests/ >/dev/null 2>&1
  docker cp deploy/pods $N-world:/connect/deploy/ >/dev/null 2>&1
  docker exec -d $N-world sh -c 'python3 /connect/deploy/pods/world.py >/tmp/world.log 2>&1'
  docker run -d --name $N-db --network $N --network-alias db.connect.test -v $N-tls:/tls:ro --tmpfs /var/lib/postgresql \
    -e POSTGRES_PASSWORD=made-up --entrypoint sh $POSTGRES -c 'install -o postgres -m 600 /tls/server.key /server.key &&
      exec docker-entrypoint.sh postgres -c ssl=on -c ssl_cert_file=/tls/server.pem -c ssl_key_file=/server.key' >/dev/null
  until docker exec $N-db pg_isready -q -h 127.0.0.1; do sleep 0.3; done
  docker exec $N-db psql -q -U postgres -c "CREATE ROLE connect LOGIN PASSWORD 'made-up'" -c "CREATE DATABASE connect OWNER connect"
}
failed=0
point() { # point TEXT COMMAND...
  local text=$1 begin=$SECONDS; shift
  # In the background, because bash forgets "stop at the first error" inside an "if".
  (set -e; "$@") >"$WORK/out" 2>&1 &
  if wait $!; then echo "pass  $text ($((SECONDS - begin)) s)"
  else echo "FAIL  $text ($((SECONDS - begin)) s)"; tail -15 "$WORK/out" | cut -c1-600; failed=1; fi
}
# At the end: how the copies ended and what they logged, if a point failed.
finish() {
  if [ $failed = 1 ]; then
    for c in old 1 2; do
      docker inspect -f "--- $c: {{.State.Status}}, exit {{.State.ExitCode}}, out of memory: {{.State.OOMKilled}}" $N-$c 2>/dev/null || continue
      docker logs $N-$c 2>&1 | tail -15 | cut -c1-400
    done
  fi
  exit $failed
}
# One command of the image, in a container that can write nothing at all.
tool() { docker run --rm --name $N-tool "${POD[@]}" --memory "$MEMORY" --memory-swap "$MEMORY" "${SETTINGS[@]}" -v $N-data:/data "$@"; }
# copy NUMBER [more docker options]: a pod. Both share one network, so the second listens on 8081.
copy() {
  local number=$1; shift
  docker run -d --name $N-$number "${POD[@]}" --tmpfs /tmp --memory "$MEMORY" --memory-swap "$MEMORY" "${SETTINGS[@]}" "${PG[@]}" \
    -e CONNECT_BIND=0.0.0.0:$((8079 + number)) "$@" $IMAGE serve >/dev/null
}
check() { docker exec $N-world python3 /connect/deploy/pods/check.py "$@"; }
# answers PORT PATH: waits until it says 200.
answers() {
  for _ in $(seq 150); do
    docker exec $N-world wget -q -O /dev/null "http://127.0.0.1:$1$2" 2>/dev/null && return
    sleep 0.2
  done
  echo "port $1 does not answer $2"; return 1
}
