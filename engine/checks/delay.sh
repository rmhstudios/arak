#!/bin/bash
# Prints how long a key press takes to change the screen, for a window of the
# Mac's own and for Windows programs in each bottle.
#   delay.sh DELAY-HELPER DELAY-EXE BOTTLE...
#
# PARTS: values of ARAK_LOW_LATENCY to try in the first bottle as well.
# PICTURES: a folder for what the screen showed.
set -u
helper=$1 exe=$2 dir=$(mktemp -d)
shift 2
seconds=18 pictures=${PICTURES:-$dir}
mkdir -p "$pictures"

try() { # try name command...: a program that fills the screen, and the measuring
  local name=$1 child
  shift
  rm -f "$dir/ready"
  "$@" > "$dir/log" 2>&1 & child=$!
  for _ in $(seq 120); do
    [ -f "$dir/ready" ] && break
    kill -0 $child 2> /dev/null || break
    sleep 0.5
  done
  if [ -f "$dir/ready" ]; then
    sleep 1
    screencapture -x -t jpg "$pictures/${name//[^a-z0-9]/-}.jpg"
    printf '%-26s %s\n' "$name" "$("$helper" measure 40 2>&1 | tail -1)"
  else
    echo "$name: no window"
  fi
  wait $child
  grep -E 'failed|frames|drawn' "$dir/log" | sed 's/^/    /'
}
native() { : > "$dir/ready"; exec "$helper" native $seconds; }
windows() { arak run --bottle "$1" "$exe" "$2" $seconds "Z:$dir/ready"; }

try "the Mac itself" native
for bottle in "$@"; do
  # The Macs these checks run on have no other OpenGL.
  arak run --bottle "$bottle" reg add 'HKCU\Software\Wine\Mac Driver' \
    /v AllowSoftwareRendering /d y /f > "$dir/log" 2>&1 || cat "$dir/log"
  for with in gl d3d11 d3d11-1; do try "$bottle, $with" windows "$bottle" "$with"; done
done
for part in ${PARTS:-}; do
  export ARAK_LOW_LATENCY=$part
  for with in gl d3d11; do try "$1, $with, parts $part" windows "$1" "$with"; done
done
rm -r "$dir"
