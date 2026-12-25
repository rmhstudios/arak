#!/bin/bash
# Plays a game that uses the Mac's own Steam, which nothing here changes. For
# after play.sh, which signs Arak in and installs the game.
#
#   mac-steam.sh FOLDER    with the engine's real.exe
. "$(dirname "$0")/common.sh"
tests=$1
data="$HOME/Library/Application Support/Steam"
library="$data/Steam.AppBundle/Steam/Contents/MacOS"
servers=https://client-update.fastly.steamstatic.com

open_steam() { open -g -j -a /Applications/Steam.app --args -silent; }
quit_steam() {
  open -g steam://exit
  for _ in $(seq 40); do pgrep -xq steam_osx || return 0; sleep 1; done
  pkill -9 -x steam_osx
  sleep 5
  return 1
}
out_of_sight() { # no window of Steam's in the pictures' lists while the game was there
  local seen
  seen=$(grep -lwi helltaker "$PRIVATE"/*-mac-steam-*.screen.txt) || return 1
  # shellcheck disable=SC2086
  ! grep -qE $'\tSteam Helper\t.*\tSteam$' $seen
}
closing_mac() { # Arak goes, the game stays, and the Mac's Steam follows the game
  arak play "$key" > "$PRIVATE/mac-closing.txt" 2>&1 & local app=$! last
  for _ in $(seq 60); do sleep 5; grep -q Playing "$PRIVATE/mac-closing.txt" && break; done
  kill -9 "$app"
  arak finish > "$PRIVATE/mac-finish.txt" 2>&1 & last=$!
  sleep 20
  running helltaker.exe && pgrep -xq steam_osx && kill -0 "$last" || return 1
  pkill -i -f helltaker.exe
  for _ in $(seq 40); do sleep 3; kill -0 "$last" 2> /dev/null || break; done
  ! pgrep -xq steam_osx && ! running wineserver
}
check() { # check name: asks Steam what a game's own library would
  (
    export ARAK_MAC_STEAM=1 STEAM_COMPAT_CLIENT_INSTALL_PATH=$library SteamAppId=$game SteamGameId=$game
    arak run "$(ls "$ARAK_HOME"/engines/*/engine/lib/arak/steam.exe)" "Z:${tests//\//\\}\\real.exe"
  ) > "$PRIVATE/$1.txt" 2>&1
  grep -aE '^(ok|FAILED|note) ' "$PRIVATE/$1.txt"
  grep -aq "a ticket for online games" "$PRIVATE/$1.txt" && ! grep -aq '^FAILED' "$PRIVATE/$1.txt"
}

# Valve's own copy, checked against their list.
mkdir -p "$PRIVATE/steam-app" && (
  cd "$PRIVATE/steam-app" &&
    curl -fsS --retry 5 -o list "$servers/steam_client_osx" &&
    file=$(grep -oE 'appdmg_osx\.zip\.[0-9a-f]{40}' list | head -1) &&
    sum=$(grep -A2 "\"$file\"" list | sed -nE 's/.*"sha2"[[:space:]]+"([0-9a-f]{64})".*/\1/p') &&
    curl -fsS --retry 5 -o app.zip "$servers/$file" &&
    echo "$sum  app.zip" | shasum -a 256 -c - && unzip -q app.zip &&
    tar -xzf SteamMacBootstrapper.tar.gz -C /Applications
) > "$PRIVATE/steam-app.txt" 2>&1
result "install Steam for Mac" $?
rm -rf "$PRIVATE/steam-app"
codesign --verify --deep /Applications/Steam.app 2> "$PRIVATE/steam-signature.txt"
result "its signature is Valve's" $?

open -a /Applications/Steam.app
ok=1
for i in $(seq 30); do
  sleep 10
  look "mac-update-$i"
  "$hand" tap "don't allow"
  if shows "sign in to steam"; then ok=0; break; fi
done
result "update it to its sign-in window" $ok
fill_in "$data"
ok=$?
result "sign in to Steam for Mac" $ok
sleep 30
look mac-login-done
quit_steam
result "Steam for Mac quits when asked" $?

if [ $ok = 0 ]; then
  configure settings.json "c['macSteam'] = True"
  play mac-steam 24
  result "play it through the Mac's Steam" $?
  out_of_sight
  result "Steam stays out of sight" $?
  sleep 25
  ! pgrep -xq steam_osx
  result "the Mac's Steam closes with the game" $?
  closing_mac
  result "the Mac's Steam closes after Arak and the game" $?

  open_steam
  sleep 20
  check mac-check
  result "Steam answers, with Valve's files in the bottle" $?
  # A bottle that never had the Windows client gets Arak's.
  for f in steamclient.dll steamclient64.dll; do
    cp "$(dirname "$(ls "$ARAK_HOME"/engines/*/engine/lib/arak/steam.exe)")/$f" "$steam/$f"
  done
  check mac-check-own
  result "Steam answers, with Arak's files" $?
  look mac-check
  quit_steam
fi
cp -R "$data/logs" "$PRIVATE/mac-steam-logs" 2> /dev/null
exit $failed
