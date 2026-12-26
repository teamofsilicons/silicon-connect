#!/bin/bash
# All backend tests of a finished image, for a deploy: deploy/pods/test.sh IMAGE
# It ends with 0 only when every point of both passed. The second also runs when the first one fails.
set -uo pipefail
cd "$(dirname "$0")/../.."
IMAGE=${1:?Which image? deploy/pods/test.sh IMAGE}
export IMAGE
failed=()
for test in deploy/pods/two-copies.sh tests/pods/api.sh; do
  echo "== $test"
  bash "$test" "$IMAGE" || failed+=("$test")
done
[ ${#failed[@]} = 0 ] || { echo "Failed: ${failed[*]}"; exit 1; }
echo "Everything passed."
