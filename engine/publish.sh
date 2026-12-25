#!/bin/bash
# Publishes the engines the app has manifests for and that are not out yet: the
# very archives the Engine workflow built and tried, checked against the
# manifest. Needs `gh` with GH_TOKEN and GH_REPO.
. "$(dirname "$0")/common.sh"
for manifest in "$engine"/../crates/arak-core/data/engines/x64-arak-*.json; do
  [ -f "$manifest" ] || continue
  version=$(basename "$manifest" .json)
  version=${version#x64-arak-}
  if gh api "repos/$GH_REPO/releases/tags/engine-$version" --silent 2> /dev/null; then
    echo "engine-$version is out already"
    continue
  fi
  # The workflow names what it built after its manifest.
  name=engine-$(shasum -a 256 "$manifest" | cut -c 1-16)
  read -r run commit < <(gh api "repos/$GH_REPO/actions/artifacts?name=$name" --jq \
    '[.artifacts[] | select(.expired | not)][0].workflow_run | "\(.id) \(.head_sha)"')
  [ "${run:-null}" != null ] || { echo "nothing built is $name"; exit 1; }
  dist=$WORK/publish-$version
  rm -rf "$dist"
  gh run download "$run" --name "$name" --dir "$dist"
  cmp "$manifest" "$dist/$(basename "$manifest")"
  python3 - "$manifest" "$dist" <<'PY'
import hashlib, json, os, sys

manifest, dist = sys.argv[1:]
ours = 0
for name, part in json.load(open(manifest))["components"].items():
    if "/rmhstudios/arak/" in part["url"]:
        data = open(os.path.join(dist, os.path.basename(part["url"])), "rb").read()
        assert hashlib.sha256(data).hexdigest() == part["sha256"], name
        ours += 1
assert ours >= 3, ours
PY
  # The licences ask for the sources to be where the build is.
  sources=()
  for input in crossover nettle libtasn1 gnutls; do
    file=$(fetch "$input")
    source=$dist/source-$(basename "${file#*/inputs/*-}")
    cp "$file" "$source"
    sources+=("$source")
  done
  bridge=
  if compgen -G "$dist/arak-bridge-*" > /dev/null; then
    bridge="

\`arak-bridge\` lets games use the Mac's own Steam. It contains Valve's lsteamclient from [Proton](https://github.com/ValveSoftware/Proton/tree/proton_10.0/lsteamclient), which is under the Steamworks SDK licence and not a free one; the licence is in the archive. The engine works without this part."
  fi
  # Not at the commit it was built from: GitHub refuses a workflow a release
  # there once the files in .github/workflows have changed since.
  gh release create "engine-$version" --target "$GITHUB_SHA" --latest=false \
    --title "Engine $version" --notes "What Arak runs games on. The app installs it by itself.

Wine 11.0 built from source: the \`source-\` files here, with the changes in [\`engine\`](https://github.com/$GH_REPO/tree/$commit/engine).$bridge" \
    "$dist"/arak-*.tar.xz "$dist"/x64-arak-*.json "${sources[@]}"
done
