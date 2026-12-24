#!/bin/bash
# Runs the waiting code of the patched Wine, which only builds on a Mac, with
# this library on any system, and looks for lost wake-ups.
. "$(dirname "$0")/../../common.sh"
wine_source
here=$engine/sync/wine out=$WORK/sync-check
mkdir -p "$out"
python3 - "$WORK/wine/dlls/ntdll/unix/msync.c" > "$out/msync.inc" <<'PY'
import sys

text = open(sys.argv[1]).read()
for start, end in [
    ("struct semaphore\n", "typedef struct\n{\n    mach_msg"),
    ("/* The Rust half", "static const mach_msg_bits_t"),
    ("/* Every wait returns", "int do_msync("),
    ("/* Returns whether a thread was woken", "NTSTATUS msync_query_semaphore_obj"),
    ("NTSTATUS msync_set_event_obj", "NTSTATUS msync_pulse_event_obj"),
    ("NTSTATUS msync_release_mutex_obj", "NTSTATUS msync_query_mutex_obj"),
    ("static NTSTATUS do_single_wait", "#else /* __APPLE__ */"),
]:
    at = text.index(start)
    print(text[at : text.index(end, at)])
PY
(cd "$engine/sync" && cargo build -q --release --locked --target-dir "$out/target")
clang -g -O1 -Wall -Wno-unused -I "$out" "$here/check.c" "$out/target/release/libarak_sync.a" \
  -lpthread -o "$out/check"
for seed in 1 2 3 4 5 6; do timeout 60 "$out/check" "$seed" 30000; done
