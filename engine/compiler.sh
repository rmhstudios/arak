# Sets up a compiler for 64-bit Intel on a Mac of either kind. Sourced by the
# two scripts that need one.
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
