#!/bin/bash
# Builds DXMT's d3d11.dll, the part that decides how many frames a game may be
# ahead of the screen, with our patches. The rest is DXMT's own release.
#   dxmt.sh SOURCE RELEASE OUT    WINEBUILD=... marks the result as Wine's own
#
# One shader needs Apple's compiler. The release has it, built from the same
# source, so it comes from there and this runs on Linux.
set -euo pipefail
src=$(cd "$1" && pwd) release=$(cd "$2" && pwd)
mkdir -p "$3"
out=$(cd "$3" && pwd)
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT

python3 -I - "$release/x86_64-windows/d3d11.dll" > "$work/dxmt_command.h" <<'PY'
import re, struct, sys
dll = open(sys.argv[1], "rb").read()
# A Metal library starts with this and says how long it is.
found = [m.start() for m in re.finditer(b"MTLB", dll)]
found = [(at, struct.unpack_from("<Q", dll, at + 16)[0]) for at in found]
found = [(at, size) for at, size in found if 1024 < size < len(dll) - at]
if len(found) != 1:
    sys.exit(f"expected one Metal library, found {found}")
at, size = found[0]
print("static const unsigned char dxmt_command[] = {" + ",".join(map(str, dll[at:at + size])) + "};")
print(f"static const unsigned int dxmt_command_len = {size};")
PY
echo '#define DXMT_VERSION "v0.80-arak"' > "$work/version.h"

sources=(
  libs/DXBCParser/{DXBCUtils,BlobContainer,ShaderBinary}.cpp
  src/util/{util_env,util_string,util_bloom,thread,wsi_monitor_win32,wsi_window_win32,wsi_platform_win32}.cpp
  src/util/com/{com_guid,com_private_data}.cpp src/util/config/config.cpp src/util/log/log.cpp
  src/util/sha1/{sha1.c,sha1_util.cpp}
)
while read -r file; do sources+=("$file"); done < <(cd "$src" && python3 -I - <<'PY'
import re
for part, name in (("dxmt", "dxmt_src"), ("d3d11", "d3d11_src"), ("d3d11", "d3d10_src")):
    text = open(f"src/{part}/meson.build").read()
    for file in re.findall(r"'([^']+\.cpp)'", re.search(name + r" = \[(.*?)\]", text, re.S)[1]):
        print(f"src/{part}/{file}")
PY
)

build() { # build TRIPLE FOLDER flags...
  local triple=$1 folder=$2 obj=$work/$2
  shift 2
  mkdir -p "$obj" "$out/$folder"
  export triple obj work src flags="$*"
  # shellcheck disable=SC2016
  printf '%s\n' "${sources[@]}" | xargs -P "$(getconf _NPROCESSORS_ONLN)" -I{} bash -euc '
    file={} compiler=(g++-posix -std=c++20) name=${file//\//_}
    [ "${file##*.}" = c ] && compiler=(gcc-posix)
    cd "$src"
    "$triple-${compiler[@]}" -O3 -DNDEBUG -DNOMINMAX -D_WIN32_WINNT=0xa00 -DDXMT_PAGE_SIZE=4096 -w $flags \
      -I"$work" -Iinclude -Ilibs -Isrc/util -Isrc/dxmt -Isrc/airconv -Isrc/winemetal -Isrc/dxgi -Isrc/d3d11 \
      -c "$file" -o "$obj/${name//../_}.o"'
  "$triple-windres" -i "$src/src/d3d11/version.rc" -o "$obj/version.o"
  "$triple-g++-posix" -shared -static -s -Wl,--file-alignment=4096 "$@" -o "$out/$folder/d3d11.dll" \
    "$obj"/*.o "$src/src/d3d11/d3d11.def" "$release/$folder/dxgi.dll" "$release/$folder/winemetal.dll" -lgdi32 -ldxguid -luuid
  ${WINEBUILD:-winebuild} --builtin "$out/$folder/d3d11.dll"
}
build x86_64-w64-mingw32 x86_64-windows
build i686-w64-mingw32 i386-windows -msse -msse2 -msse3 -mfpmath=sse -mpreferred-stack-boundary=2 \
  -Wl,--enable-stdcall-fixup -Wl,--kill-at
