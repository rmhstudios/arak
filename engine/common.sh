# Shared by the build steps. Everything they make goes into $WORK.
set -euo pipefail
engine=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)
WORK=${WORK:-$engine/build}
mkdir -p "$WORK/inputs"
jobs=$(getconf _NPROCESSORS_ONLN)

# fetch name: prints the path of a pinned download, checked against its SHA-256.
fetch() {
  local url sha file
  { read -r url; read -r sha; } < <(python3 -c '
import json, sys
i = json.load(open(sys.argv[1]))[sys.argv[2]]
print(i["url"], i["sha256"], sep="\n")' "$engine/inputs.json" "$1")
  file=$WORK/inputs/$sha-${url##*/}
  if [ ! -f "$file" ]; then
    curl -fsSL --retry 5 --retry-all-errors --speed-limit 10000 --speed-time 30 -o "$file.part" "$url"
    echo "$sha  $file.part" | shasum -a 256 -c - >&2
    mv "$file.part" "$file"
  fi
  echo "$file"
}

# The patched Wine source, in $WORK/wine.
wine_source() {
  [ -f "$WORK/wine/.patched" ] && return
  rm -rf "$WORK/wine"
  mkdir "$WORK/wine"
  tar -xzf "$(fetch crossover)" -C "$WORK/wine" --strip-components 2 sources/wine
  local p
  for p in "$engine"/patches/*.patch; do
    patch -s -p1 -d "$WORK/wine" < "$p" || { echo "does not apply: $p"; exit 1; }
  done
  # Valve's bridge from Windows games to the system's own Steam.
  local proton
  proton=$(fetch proton)
  tar -xzf "$proton" -C "$WORK/wine/dlls" --strip-components 1 "Proton-${proton##*-}/lsteamclient"
  for p in "$engine"/patches/steam/*.patch; do patch -s -p1 -d "$WORK/wine/dlls" < "$p"; done
  touch "$WORK/wine/.patched"
}

# What both halves are configured without.
without=()
for x in alsa capi cups dbus ffmpeg fontconfig gphoto krb5 netapi oss pcap pcsclite \
  pulse sane udev usb v4l2 wayland x; do without+=("--without-$x"); done
# GCC's default for 32-bit code is the x87 unit, which Rosetta runs slowly.
# Windows only promises a stack aligned to 4 bytes, hence the last flag.
flags32="-g -O2 -msse2 -mfpmath=sse -mincoming-stack-boundary=2"
