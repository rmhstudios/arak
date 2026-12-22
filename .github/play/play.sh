#!/bin/bash
# Signs in to Steam, installs a small free game and plays it, all with Arak.
#
# The log is public, so it only says how each part went. What the programs
# print and what the screen shows can name the account: that goes to $PRIVATE,
# which the workflow encrypts.
set -u
: "${PRIVATE:?}" "${ARAK_HOME:?}" "${STEAM_USERNAME:?}" "${STEAM_PASSWORD:?}" "${STEAM_SHARED_SECRET:?}"
# Out of the environment, so no game or launcher gets to see them.
username=$STEAM_USERNAME password=$STEAM_PASSWORD secret=$STEAM_SHARED_SECRET
unset STEAM_USERNAME STEAM_PASSWORD STEAM_SHARED_SECRET
here=$(cd "$(dirname "$0")" && pwd)
game=1289310 # Helltaker: free, 350 MB, Direct3D 11
key=steam:$game
steam="$ARAK_HOME/bottles/Main/prefix/drive_c/Program Files (x86)/Steam"
hand=$PRIVATE/../hand
# The sign-in has to outlive each command here, so the keychain is needed.
unset ARAK_NO_KEYCHAIN
failed=0
mkdir -p "$PRIVATE"

result() { # result name ok?
  if [ "$2" = 0 ]; then echo "ok      $1"; else echo "FAILED  $1"; failed=1; fi
}
code() {
  SECRET=$secret python3 - <<'PY'
import base64, hashlib, hmac, os, struct, time
secret = base64.b64decode(os.environ["SECRET"].strip())
h = hmac.new(secret, struct.pack(">Q", int(time.time()) // 30), hashlib.sha1).digest()
at = h[19] & 15
n = struct.unpack(">I", h[at:at + 4])[0] & 0x7FFFFFFF
out = ""
for _ in range(5):
    out += "23456789BCDFGHJKMNPQRTVWXY"[n % 26]
    n //= 26
print(out.lower())
PY
}
new_code() { # Steam takes each code once
  sleep $((31 - $(date +%s) % 30))
  code
}
look() { # look name: a picture and the windows
  local at
  at=$(date +%H%M%S)-$1
  screencapture -x -t jpg "$PRIVATE/$at.jpg"
  "$hand" windows > "$PRIVATE/$at.windows.txt" 2>&1
}
shows() { "$hand" windows 2> /dev/null | grep -qi -- "$1"; }
configure() { # configure file python-statement about c
  python3 - "$ARAK_HOME/$1" "$2" <<'PY'
import json, sys
c = json.load(open(sys.argv[1]))
exec(sys.argv[2])
json.dump(c, open(sys.argv[1], "w"))
PY
}
stop() { # stop pid: Arak ends the whole bottle on Ctrl-C
  kill -INT "$1" 2> /dev/null
  for _ in $(seq 20); do kill -0 "$1" 2> /dev/null || return 0; sleep 1; done
  kill -INT "$1" 2> /dev/null
  sleep 2
  kill "$1" 2> /dev/null
}
play() { # play name: plays for a minute and a half and looks at it
  arak play "$key" > "$PRIVATE/$1.txt" 2>&1 & local app=$!
  for i in $(seq 9); do
    sleep 10
    look "$1-$i"
    [ "$i" -ge 3 ] && "$hand" key 36
    kill -0 "$app" 2> /dev/null || break
  done
  kill -0 "$app" 2> /dev/null && shows helltaker
  local ok=$?
  stop "$app"
  return $ok
}

swiftc -O "$here/hand.swift" -o "$hand" 2> "$PRIVATE/swiftc.txt"
result "build the hand" $?
"$hand" allowed
system_profiler SPDisplaysDataType | grep -E "Chipset|Metal" || true

arak setup > "$PRIVATE/setup.txt" 2>&1
result "set up Arak" $?

ok=1
for _ in 1 2; do
  if printf '%s\n%s\n' "$password" "$(new_code)" \
    | arak login steam --account "$username" > "$PRIVATE/login.txt" 2>&1; then
    ok=0
    break
  fi
done
result "sign in to Steam" $ok
arak library --refresh > "$PRIVATE/library.txt" 2>&1
result "read the library in a new process (keychain)" $?
arak install "$game" > "$PRIVATE/install.txt" 2>&1
result "add and install a free game" $?

configure settings.json "c.setdefault('games', {}).setdefault('$key', {})['withoutSteam'] = True"
play direct
result "play it without the Steam client" $?

# The Windows client. Its interface hangs with fast sync, see Arak's notes.
configure settings.json "c['games']['$key']['withoutSteam'] = False"
configure bottles/Main/bottle.json "c['sync'] = 'none'"
arak component install steam > "$PRIVATE/steam-install.txt" 2>&1
arak steam > "$PRIVATE/steam-update.txt" 2>&1 & app=$!
ok=1
for i in $(seq 50); do
  sleep 30
  look "update-$i"
  if shows "sign in to steam"; then ok=0; break; fi
  kill -0 $app 2> /dev/null || { arak steam >> "$PRIVATE/steam-update.txt" 2>&1 & app=$!; }
done
result "update the Windows client to its sign-in window" $ok
sleep 10
look update-done
stop $app

arak run "$steam/steam.exe" -login "$username" "$password" > "$PRIVATE/steam-login.txt" 2>&1 & app=$!
signed_in() { grep -q '"RememberPassword"[[:space:]]*"1"' "$steam/config/loginusers.vdf" 2> /dev/null; }
ok=1
for i in $(seq 24); do
  sleep 10
  look "login-$i"
  if [ $((i % 6)) = 3 ]; then
    "$hand" type "$(new_code)"
    sleep 3
    look "login-$i-code"
  fi
  if signed_in; then ok=0; break; fi
done
result "sign in to the Windows client" $ok
sleep 20
look login-done
stop $app
configure bottles/Main/bottle.json "c['sync'] = 'msync'"
if [ $ok = 0 ]; then
  play steam
  result "play it through the Steam client" $?
fi

cp -R "$steam/logs" "$PRIVATE/steam-logs" 2> /dev/null
cp "$steam/config/loginusers.vdf" "$PRIVATE/" 2> /dev/null
cp -R "$ARAK_HOME/logs" "$PRIVATE/arak-logs" 2> /dev/null
exit $failed
