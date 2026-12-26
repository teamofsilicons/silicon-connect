#!/bin/bash
# What one copy needs, with a quarter of a processor and 128 MB. Run it before and after a change to compare.
#   deploy/pods/measure.sh      or, for an image that exists: IMAGE=name CPUS=0.25 MEMORY=128m deploy/pods/measure.sh
set -euo pipefail
export MEMORY=${MEMORY:-128m}
. "$(dirname "$0")/lib.sh"

# Processor time used so far, in milliseconds, and memory in use, from Docker itself.
used() {
  docker run --rm --pid container:$N-1 --network none $PYTHON sh -c 'cat /proc/1/stat /proc/1/status' |
    awk 'NR == 1 { cpu = ($14 + $15) * 10 } /^VmRSS/ { memory = $2 / 1024 } END { printf "%d %.0f\n", cpu, memory }'
}
start_around
tool "${PG[@]}" $IMAGE migrate >/dev/null
copy 1 --cpus "${CPUS:-0.25}"
answers 8080 /readyz
sleep 10
read -r before _ < <(used); begin=$(date +%s)
sleep 20
read -r after memory < <(used)
echo "Image:          $(docker image inspect -f '{{.Size}}' $IMAGE | awk '{printf "%.0f MB", $1 / 1e6}')"
echo "Idle memory:    $memory MB"
echo "Idle processor: $(((after - before) / ($(date +%s) - begin))) thousandths of one processor, over 20 seconds"
echo "Connections:    $(check load "${SECONDS_OF_LOAD:-15}")"
read -r _ memory < <(used)
echo "Memory after:   $memory MB"
