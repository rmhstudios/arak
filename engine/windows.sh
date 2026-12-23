#!/bin/bash
# The Windows half of Wine: every DLL and program, 32- and 64-bit, and the data
# files. Needs mingw-w64 and no Mac.
. "$(dirname "$0")/common.sh"
wine_source
mkdir -p "$WORK/windows" && cd "$WORK/windows"
if [ ! -f Makefile ]; then
  # The two Mac drivers have a Windows half too, which configure leaves out on
  # other systems.
  enable_winemac_drv=yes enable_winecoreaudio_drv=yes ../wine/configure \
    --prefix=/engine --enable-archs=i386,x86_64 --with-mingw --disable-tests \
    "${without[@]}" --without-gstreamer --without-opengl --without-sdl --without-vulkan \
    i386_CFLAGS="$flags32"
fi
"$engine/install.py" windows "$WORK/out/engine" "$jobs"

share=$WORK/out/engine/share/wine
mkdir -p "$share/mono" "$share/gecko"
tar -xJf "$(fetch mono)" -C "$share/mono"
tar -xJf "$(fetch gecko-x86)" -C "$share/gecko"
tar -xJf "$(fetch gecko-x86_64)" -C "$share/gecko"
