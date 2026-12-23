#!/bin/bash
# The Mac half of Wine and the libraries it loads. Runs on a Mac of either kind
# and builds for 64-bit Intel, which is what Rosetta translates.
#
#   mac.sh libraries   FreeType, GnuTLS and SDL, into $WORK/libraries
#   mac.sh wine        Wine's Mac half, into $WORK/out/engine
if [ "$(uname -m)" != x86_64 ]; then exec arch -x86_64 /bin/bash "$0" "$@"; fi
. "$(dirname "$0")/common.sh"
export MACOSX_DEPLOYMENT_TARGET=14.0
libs=$WORK/libraries

# Everything around the compiler believes this is an Intel Mac. The compiler
# itself runs natively where it can.
mkdir -p "$WORK/bin"
native=
if [ "$(sysctl -n hw.optional.arm64 2>/dev/null)" = 1 ]; then native="/usr/bin/arch -arm64 "; fi
# Only the clang in /usr/bin looks for the SDK by itself.
SDKROOT=$(xcrun --sdk macosx --show-sdk-path)
export SDKROOT
for tool in clang clang++; do
  printf '#!/bin/sh\nexec %s%s -arch x86_64 "$@"\n' "$native" "$(xcrun -f $tool)" > "$WORK/bin/$tool-x86_64"
  chmod +x "$WORK/bin/$tool-x86_64"
done
echo 'int main(void) { return 0; }' > "$WORK/bin/hello.c"
"$WORK/bin/clang-x86_64" -o "$WORK/bin/hello" "$WORK/bin/hello.c"
"$WORK/bin/hello"
ccache=$(command -v ccache || true)
export CC="${ccache:+$ccache }$WORK/bin/clang-x86_64" CXX="${ccache:+$ccache }$WORK/bin/clang++-x86_64"

build() { # build folder configure-argument...
  echo "== $1"
  cd "$WORK/libsrc/$1"
  shift
  ./configure --build=x86_64-apple-darwin --prefix="$libs" --libdir="$libs/lib" \
    --disable-static --enable-shared "$@" > configure.out 2>&1 \
    || { tail -20 configure.out; grep -B4 -A8 'error:' config.log | tail -60; exit 1; }
  make -j "$jobs" > make.out 2>&1 || { tail -60 make.out; exit 1; }
  make install > install.out 2>&1 || { tail -40 install.out; exit 1; }
}

libraries() {
  rm -rf "$libs" "$WORK/libsrc"
  mkdir -p "$libs" "$WORK/libsrc/sdl"
  tar -xzf "$(fetch crossover)" -C "$WORK/libsrc" --strip-components 1 sources/gnutls sources/freetype
  tar -xzf "$(fetch sdl)" -C "$WORK/libsrc/sdl" --strip-components 1
  # Homebrew's libraries are for another processor: keep them out of sight.
  export PKG_CONFIG_LIBDIR=$libs/lib/pkgconfig
  export CPPFLAGS="-I$libs/include" LDFLAGS="-L$libs/lib -Wl,-headerpad_max_install_names"
  # Its configure tests the compiler with C that C23 no longer allows.
  build gnutls/gmp --enable-fat --with-pic CFLAGS="-O2 -std=gnu17"
  (cd "$WORK/libsrc/gnutls/nettle" && autoconf && autoheader)
  build gnutls/nettle --enable-fat --disable-documentation --disable-openssl
  build gnutls/gnutls --with-included-libtasn1 --with-included-unistring \
    --without-p11-kit --without-idn --without-zlib --without-brotli --without-zstd \
    --without-tpm --without-tpm2 --disable-cxx --disable-doc --disable-tools --disable-tests \
    --disable-nls --disable-guile --disable-libdane
  build freetype --without-harfbuzz --without-brotli --without-png --with-zlib=yes --with-bzip2=yes
  build sdl --disable-video-x11 --disable-video-vulkan
  # Found next to each other, wherever the engine is installed.
  local f
  for f in "$libs"/lib/*.dylib; do
    [ -L "$f" ] || rename "$f"
  done
}

# rename file: turns the library paths of this build into @rpath names.
rename() {
  local path
  case $1 in *.dylib) install_name_tool -id "@rpath/$(otool -D "$1" | tail -1 | sed 's|.*/||')" "$1" ;; esac
  otool -L "$1" | awk 'NR > 1 {print $1}' | { grep "^$libs/" || true; } | while read -r path; do
    install_name_tool -change "$path" "@rpath/${path##*/}" "$1"
  done
}

wine() {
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
    local gst=$WORK/gstreamer
    # configure looks for the libraries' plain names.
    mkdir -p gstlink
    local l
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

  local out=$WORK/out f
  mkdir -p "$out/frameworks"
  for f in freetype.6 gmp.10 gnutls.30 hogweed.6 nettle.8 SDL2-2.0.0; do
    cp -L "$libs/lib/lib$f.dylib" "$out/frameworks/"
  done
  lipo -thin x86_64 -output "$out/frameworks/libMoltenVK.dylib" "$libs/lib/libMoltenVK.dylib"
  find "$out/engine/lib/wine/x86_64-unix" "$out/frameworks" -type f -exec strip -x {} + 2> /dev/null
  # The one module linked to libraries of ours; the rest look theirs up.
  install_name_tool -add_rpath @loader_path/../../../../frameworks \
    "$out/engine/lib/wine/x86_64-unix/winegstreamer.so"

  # Nothing may depend on this machine.
  local strays
  strays=$(find "$out" -type f \( -name '*.so' -o -name '*.dylib' -o -path '*/bin/*' \) \
    -exec otool -L {} + | grep -E '^\s+/' | grep -vE '^\s+/(usr/lib|System)/' || true)
  if [ -n "$strays" ]; then echo "$strays"; exit 1; fi
  find "$out" -type f | wc -l
}

"${1:?libraries or wine}"
