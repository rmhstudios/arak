#!/bin/bash
# Joins both halves with the graphics layers and packs what the app installs.
#
#   pack.sh VERSION    needs $WORK/out/engine, $WORK/out/frameworks and
#                      $WORK/gstreamer; leaves archives and a manifest in $WORK/dist
. "$(dirname "$0")/common.sh"
version=${1:?version}
out=$WORK/out dist=$WORK/dist
rm -rf "$dist" "$out/renderers" "$out/bridge" "$WORK/pack"
mkdir -p "$dist" "$WORK/pack/dxmt" "$WORK/pack/dxvk" "$out/renderers/dxmt" "$out/renderers/dxvk/wine"

# Each Mac library is the other half of a Windows one.
wine=$out/engine/lib/wine
for f in "$wine"/x86_64-unix/*.so; do
  name=$(basename "$f" .so)
  for half in x86_64-windows i386-windows; do
    compgen -G "$wine/$half/$name.*" > /dev/null || { echo "$half has no $name"; exit 1; }
  done
done

cp -R "$WORK"/gstreamer/lib/. "$out/frameworks/"

tar -xzf "$(fetch dxmt)" -C "$WORK/pack/dxmt" --strip-components 1
cp -R "$WORK/pack/dxmt" "$out/renderers/dxmt/wine"
cp -R "$out/dxmt/." "$out/renderers/dxmt/wine/"
# Wine only looks for a builtin in an overlay when its own folder has one of
# that name, and this one has no counterpart in Wine.
for half in x86_64-windows i386-windows; do
  cp "$WORK/pack/dxmt/$half/winemetal.dll" "$out/engine/lib/wine/$half/"
done

tar -xzf "$(fetch dxvk)" -C "$WORK/pack/dxvk" --strip-components 1
cp -R "$WORK/pack/dxvk/x64" "$out/renderers/dxvk/wine/x86_64-windows"
cp -R "$WORK/pack/dxvk/x32" "$out/renderers/dxvk/wine/i386-windows"

mkdir -p "$out/engine/share/licences"
cp "$engine/README.md" "$engine/LICENCES.md" "$out/engine/share/licences/"
tar -xzf "$(fetch crossover)" -C "$out/engine/share/licences" --strip-components 2 \
  sources/wine/COPYING.LIB sources/wine/LICENSE sources/wine/AUTHORS

# The bridge to the Mac's Steam has a licence of its own, so it is a part of its
# own: an engine without it is whole.
bridge=$out/bridge
mkdir -p "$bridge/lib/wine" "$bridge/share/licences"
mv "$out/engine/lib/arak" "$bridge/lib/"
for half in x86_64-unix x86_64-windows i386-windows; do
  mkdir "$bridge/lib/wine/$half"
  mv "$wine/$half"/lsteamclient.* "$bridge/lib/wine/$half/"
done
proton=$(fetch proton)
tar -xzOf "$proton" "Proton-${proton##*-}/lsteamclient/LICENSE" > "$bridge/share/licences/lsteamclient.txt"

pack() { # pack name folder
  XZ_OPT="-T0 -6" tar --sort=name --owner=0 --group=0 --numeric-owner --mtime=@0 \
    -C "$out" -cJf "$dist/arak-$1-$version.tar.xz" "$2"
}
pack engine engine
pack frameworks frameworks
pack renderers renderers
pack bridge bridge
"$engine/manifest.py" "$version" "$dist" > "$dist/x64-arak-$version.json"
(cd "$dist" && shasum -a 256 -- * > SHA256SUMS && cat SHA256SUMS && ls -l)
