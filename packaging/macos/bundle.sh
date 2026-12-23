#!/bin/bash
# Packs a built `arak` into Arak.app, a zip, a disk image and their checksums.
#
#   packaging/macos/bundle.sh <version> [binary] [output folder]
#
# Signs ad hoc, unless SIGN_IDENTITY names a Developer ID. With NOTARY_PROFILE,
# a profile stored by `notarytool store-credentials`, Apple notarizes it too.
set -euo pipefail

version=${1:?which version?}
cd "$(dirname "$0")/../.."
binary=${2:-target/aarch64-apple-darwin/release/arak}
out=${3:-dist}
here=packaging/macos

rm -rf "$out"
app=$out/Arak.app
mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources"
cp "$binary" "$app/Contents/MacOS/arak"
sed "s/@VERSION@/$version/g" "$here/Info.plist" > "$app/Contents/Info.plist"
plutil -lint -s "$app/Contents/Info.plist"

work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
mkdir "$work/Arak.iconset"
# At 32 pixels and less the lines in the petals only blur, so those sizes have
# a drawing without them.
icon() {
  local source=icon-1024.png
  if [ "$1" -le 32 ]; then source=icon-small-1024.png; fi
  sips -z "$1" "$1" "$here/$source" --out "$work/Arak.iconset/icon_$2.png" > /dev/null
}
for size in 16 32 128 256 512; do
  icon $size ${size}x${size}
  icon $((size * 2)) ${size}x${size}@2x
done
iconutil -c icns "$work/Arak.iconset" -o "$app/Contents/Resources/Arak.icns"

cp LICENSE NOTICE.md "$app/Contents/Resources/"
python3 packaging/licences.py > "$app/Contents/Resources/third-party-licences.txt"

identity=${SIGN_IDENTITY:--}
sign=(codesign --force --sign "$identity" --identifier com.rmhstudios.arak)
if [ "$identity" != - ]; then
  sign+=(--options runtime --timestamp --entitlements "$here/entitlements.plist")
fi
"${sign[@]}" "$app"
codesign --verify --deep --strict "$app"

if [ -n "${NOTARY_PROFILE:-}" ]; then
  ditto -c -k --keepParent "$app" "$work/notarize.zip"
  xcrun notarytool submit "$work/notarize.zip" --keychain-profile "$NOTARY_PROFILE" --wait
  xcrun stapler staple "$app"
fi

# The updater looks for exactly this name.
ditto -c -k --keepParent "$app" "$out/Arak-macos-arm64.zip"

mkdir "$work/image"
ditto "$app" "$work/image/Arak.app"
ln -s /Applications "$work/image/Applications"
# Finder and Spotlight sometimes hold the volume for a moment.
for attempt in 1 2 3 4 5; do
  if hdiutil create -quiet -ov -volname Arak -srcfolder "$work/image" -format ULFO \
    "$out/Arak-macos-arm64.dmg"; then
    break
  fi
  [ "$attempt" -lt 5 ] || exit 1
  sleep $((attempt * 3))
done

(cd "$out" && shasum -a 256 Arak-macos-arm64.zip Arak-macos-arm64.dmg > SHA256SUMS)
ls -lh "$out"
