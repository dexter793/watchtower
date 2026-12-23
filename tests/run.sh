#!/usr/bin/env bash
# Runs every test, including the ones that need cameras, against simulated ones.
#   FFMPEG=path MEDIAMTX=path tests/run.sh
# Tests that unplug or move cameras get a rig of their own. The groups run side by side.
set -u
cd "$(dirname "$0")/.."
export WATCHTOWER_FFMPEG="$FFMPEG"
PY=$(command -v python3 || command -v python)
cargo test --no-run || exit 1
group() { # port, name, test arguments
  local port=$1 name=$2; shift 2
  "$PY" -u tests/rig/rig.py "$FFMPEG" "$MEDIAMTX" "$port" > "target/rig-$name.log" 2>&1 & local rig=$!
  for _ in $(seq 60); do grep -q ready "target/rig-$name.log" && break; kill -0 $rig 2>/dev/null || break; sleep 0.25; done
  local code=1
  if grep -q ready "target/rig-$name.log"; then
    WATCHTOWER_RIG=$port WATCHTOWER_UPDATES="http://127.0.0.1:$((port + 1))/updates" WATCHTOWER_DATA="$PWD/target/test-$name" cargo test -- "$@" > "target/test-$name.log" 2>&1; code=$?
  else echo "The simulated cameras did not start" > "target/test-$name.log"; fi
  "$PY" -c "import urllib.request as u; u.urlopen('http://127.0.0.1:$((port + 1))/down')" 2>/dev/null
  kill $rig 2>/dev/null
  return $code
}
# One group only: tests/run.sh clicks
if [ $# -gt 0 ]; then group 8694 "$1" --ignored "$1"; c=$?; grep -E "^test |panicked|^waited" "target/test-$1.log"; exit $c; fi
group 8654 main & A=$!
group 8664 outage --ignored outage & B=$!
group 8684 clicks --ignored clicks & C=$!
wait $A; a=$?; wait $B; b=$?; wait $C; c=$?
grep -hE "^test |panicked|^waited|assert|test result|did not start" target/test-main.log target/test-outage.log target/test-clicks.log
exit $((a + b + c))
