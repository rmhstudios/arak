#!/bin/bash
# The libraries Wine loads: FreeType, GnuTLS and SDL, into $WORK/libraries.
. "$(dirname "$0")/compiler.sh"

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

# rename file: turns the library paths of this build into @rpath names.
rename() {
  local path
  case $1 in *.dylib) install_name_tool -id "@rpath/$(otool -D "$1" | tail -1 | sed 's|.*/||')" "$1" ;; esac
  otool -L "$1" | awk 'NR > 1 {print $1}' | { grep "^$libs/" || true; } | while read -r path; do
    install_name_tool -change "$path" "@rpath/${path##*/}" "$1"
  done
}

rm -rf "$libs" "$WORK/libsrc"
mkdir -p "$libs"
# CrossOver's sources have most of these, but not in a state that builds.
for f in nettle libtasn1 gnutls freetype sdl; do
  mkdir -p "$WORK/libsrc/$f"
  tar -xf "$(fetch $f)" -C "$WORK/libsrc/$f" --strip-components 1
done
tar -xzf "$(fetch crossover)" -C "$WORK/libsrc" --strip-components 2 sources/gnutls/gmp
# Homebrew's libraries are for another processor: keep them out of sight.
export PKG_CONFIG_LIBDIR=$libs/lib/pkgconfig
export CPPFLAGS="-I$libs/include" LDFLAGS="-L$libs/lib -Wl,-headerpad_max_install_names"
# Its configure tests the compiler with C that C23 no longer allows.
build gmp --enable-fat --with-pic CFLAGS="-O2 -std=gnu17"
build nettle --enable-fat --disable-documentation --disable-openssl
build libtasn1 --disable-doc
build gnutls --with-included-unistring \
  --without-p11-kit --without-idn --without-zlib --without-brotli --without-zstd \
  --without-tpm --without-tpm2 --disable-cxx --disable-doc --disable-tools --disable-tests \
  --disable-nls --disable-guile --disable-libdane
build freetype --without-harfbuzz --without-brotli --without-png --with-zlib=yes --with-bzip2=yes
build sdl --disable-video-x11 --disable-video-vulkan
# Found next to each other, wherever the engine is installed.
for f in "$libs"/lib/*.dylib; do
  [ -L "$f" ] || rename "$f"
done
