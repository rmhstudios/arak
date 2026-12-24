#!/bin/bash
# Prints how long a key press takes to change the screen, for a window of the
# Mac's own and for Windows programs in each bottle.
#   delay.sh DELAY-HELPER DELAY-EXE BOTTLE...
set -u
helper=$1 exe=$2 log=$(mktemp)
shift 2

try() { # try name command...: a program that fills the screen, and the measuring
  local name=$1 child
  shift
  "$@" > "$log" 2>&1 & child=$!
  for _ in $(seq 60); do
    grep -q ready "$log" && break
    kill -0 $child 2> /dev/null || break
    sleep 0.5
  done
  sleep 1
  printf '%-34s %s\n' "$name" "$("$helper" measure 40 2>&1 | tail -1)"
  wait $child
  grep -E 'failed|frames' "$log" | sed 's/^/    /'
}

native() { echo ready; exec "$helper" native 18; }
try "the Mac itself" native
for bottle in "$@"; do
  for with in gl d3d11 d3d11-1; do
    try "$bottle, $with" arak run --bottle "$bottle" "$exe" "$with" 18
  done
done
for part in ${PARTS:-}; do
  export ARAK_LOW_LATENCY=$part
  for with in gl d3d11; do
    try "Main, $with, parts $part" arak run --bottle Main "$exe" "$with" 18
  done
done
