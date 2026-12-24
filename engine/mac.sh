#!/bin/bash
# The Mac half of Wine, into $WORK/out/engine. Runs on a Mac of either kind and
# builds for 64-bit Intel, which is what Rosetta translates. Needs what
# libraries.sh and gstreamer.py made.
. "$(dirname "$0")/compiler.sh"

wine_source
mkdir -p "$WORK/mac/moltenvk"
tar -xf "$(fetch moltenvk)" -C "$WORK/mac/moltenvk" --strip-components 1
mkdir -p "$libs/lib"
(cd "$engine/sync" && cargo build --release --locked --target x86_64-apple-darwin \
  --target-dir "$WORK/sync")
cp "$WORK/sync/x86_64-apple-darwin/release/libarak_sync.a" "$libs/lib/"
cp "$WORK"/mac/moltenvk/MoltenVK/dynamic/dylib/macOS/libMoltenVK.dylib "$libs/lib/"
cd "$WORK/mac"
if [ ! -f Makefile ]; then
  gst=$WORK/gstreamer
  # configure looks for the libraries' plain names.
  mkdir -p gstlink
  for l in gstreamer-1.0 gstaudio-1.0 gsttag-1.0 gstvideo-1.0 gstbase-1.0 glib-2.0 gobject-2.0; do
    ln -sf "$gst/lib/lib$l.0.dylib" "gstlink/lib$l.dylib"
  done
  export PKG_CONFIG_LIBDIR=$libs/lib/pkgconfig
  # The Windows half comes from elsewhere, so nothing here is compiled for it,
  # but configure wants to see the compilers.
  ../wine/configure --build=x86_64-apple-darwin --prefix=/engine \
    --enable-archs=i386,x86_64 --with-mingw --disable-tests "${without[@]}" \
    --with-coreaudio --with-freetype --with-gnutls --with-gstreamer --with-sdl \
    FREETYPE_CFLAGS="-I$libs/include/freetype2" FREETYPE_LIBS="-L$libs/lib -lfreetype" \
    GNUTLS_CFLAGS="-I$libs/include" GNUTLS_LIBS="-L$libs/lib -lgnutls" \
    SDL2_CFLAGS="-I$libs/include/SDL2" SDL2_LIBS="-L$libs/lib -lSDL2" \
    GSTREAMER_CFLAGS="-I$gst/include/gstreamer-1.0 -I$gst/include/glib-2.0 -I$gst/include" \
    GSTREAMER_LIBS="-L$WORK/mac/gstlink -lgstvideo-1.0 -lgstaudio-1.0 -lgsttag-1.0 -lgstbase-1.0 -lgstreamer-1.0 -lgobject-2.0 -lglib-2.0" \
    LDFLAGS="-L$libs/lib -larak_sync -Wl,-headerpad_max_install_names" \
    || { grep -B4 -A8 'error:' config.log | tail -60; exit 1; }
  # Wine loads these by the name configure found. One that is missing is not
  # an error to configure, but it is to games.
  grep SONAME include/config.h
  for l in FREETYPE GNUTLS SDL2 VULKAN; do
    grep -q "^#define SONAME_LIB$l " include/config.h || { echo "configure did not find $l"; exit 1; }
  done
fi
python3 "$engine/install.py" mac "$WORK/out/engine" "$jobs"

out=$WORK/out
mkdir -p "$out/frameworks"
for f in freetype.6 gmp.10 gnutls.30 hogweed.6 nettle.8 tasn1.6 SDL2-2.0.0; do
  cp -L "$libs/lib/lib$f.dylib" "$out/frameworks/"
done
lipo -thin x86_64 -output "$out/frameworks/libMoltenVK.dylib" "$libs/lib/libMoltenVK.dylib"
find "$out/engine/lib/wine/x86_64-unix" "$out/frameworks" -type f -exec strip -x {} + 2> /dev/null
# The one module linked to libraries of ours; the rest look theirs up.
install_name_tool -add_rpath @loader_path/../../../../frameworks \
  "$out/engine/lib/wine/x86_64-unix/winegstreamer.so"

# Nothing may depend on this machine.
strays=$(find "$out" -type f \( -name '*.so' -o -name '*.dylib' -o -path '*/bin/*' \) \
  -exec otool -L {} + | grep -E '^\s+/' | grep -vE '^\s+/(usr/lib|System)/' || true)
if [ -n "$strays" ]; then echo "$strays"; exit 1; fi
find "$out" -type f | wc -l
