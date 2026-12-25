#!/bin/bash
# The Windows half of Wine: every DLL and program, 32- and 64-bit, and the data
# files. Needs mingw-w64 and no Mac.
. "$(dirname "$0")/common.sh"
wine_source
mkdir -p "$WORK/windows" && cd "$WORK/windows"
if [ ! -f Makefile ]; then
  # These have a Windows half too, which configure leaves out where the library
  # behind the other half is missing.
  enable_winemac_drv=yes enable_winecoreaudio_drv=yes enable_winegstreamer=yes \
    enable_opencl=yes enable_winscard=yes ../wine/configure \
    --prefix=/engine --enable-archs=i386,x86_64 --with-mingw \
    "${without[@]}" --without-gstreamer --without-opengl --without-sdl --without-vulkan \
    i386_CFLAGS="$flags32"
fi
"$engine/install.py" windows "$WORK/out/engine" "$jobs"

share=$WORK/out/engine/share/wine
mkdir -p "$share/mono" "$share/gecko"
tar -xJf "$(fetch mono)" -C "$share/mono"
tar -xJf "$(fetch gecko-x86)" -C "$share/gecko"
tar -xJf "$(fetch gecko-x86_64)" -C "$share/gecko"

# What games find in the place of Steam when they use the Mac's.
(cd "$engine/steam" && cargo build --release --locked --target x86_64-pc-windows-gnu \
  --target-dir "$WORK/steam")
mkdir -p "$WORK/out/engine/lib/arak"
cp "$WORK/steam/x86_64-pc-windows-gnu/release/steam.exe" "$WORK/out/engine/lib/arak/"
client() { "$1-w64-mingw32-gcc" -O2 -Wall -shared -nostdlib -s -Wl,-e,"$2" "$engine/steam/client.c" -o "$WORK/out/engine/lib/arak/$3"; }
client i686 _start steamclient.dll
client x86_64 start steamclient64.dll

# The part of DXMT that we change. `out/dxmt` goes over its release.
mkdir -p "$WORK/dxmt" "$WORK/dxmt-release"
tar -xzf "$(fetch dxmt-source)" -C "$WORK/dxmt" --strip-components 1
tar -xzf "$(fetch dxmt)" -C "$WORK/dxmt-release" --strip-components 1
for p in "$engine"/patches/dxmt/*.patch; do patch -s -p1 -d "$WORK/dxmt" < "$p"; done
WINEBUILD=$PWD/tools/winebuild/winebuild "$engine/dxmt.sh" "$WORK/dxmt" "$WORK/dxmt-release" "$WORK/out/dxmt"

# To check the engine with, not part of it: Wine's own tests of how threads
# wait, a benchmark, and what our patches fix.
tests=$WORK/tests
mkdir -p "$tests"
for dll in kernel32 ntdll; do
  file=dlls/$dll/tests/x86_64-windows/${dll}_test.exe
  make -j "$jobs" "$file"
  cp "$file" "$tests/"
done
(cd "$engine/bench" && cargo build --release --locked --target x86_64-pc-windows-gnu \
  --target-dir "$WORK/bench")
cp "$WORK/bench/x86_64-pc-windows-gnu/release/arak-bench.exe" "$tests/"
for arch in i686 x86_64; do
  $arch-w64-mingw32-gcc -O2 -Wall "$engine/checks/late-io.c" -o "$tests/late-io-$arch.exe" -lws2_32
done
for arch in i686 x86_64; do
  $arch-w64-mingw32-gcc -O2 -Wall "$engine/checks/steam/game.c" -o "$tests/steam-$arch.exe" -ladvapi32
done
x86_64-w64-mingw32-gcc -O2 -Wall "$engine/checks/steam/real.c" -o "$tests/real.exe" -ladvapi32
cp "$engine/checks/steam/native.c" "$tests/"
x86_64-w64-mingw32-gcc -O2 -Wall "$engine/checks/delay.c" -o "$tests/delay.exe" \
  -ld3d11 -ldxgi -lopengl32 -lgdi32
