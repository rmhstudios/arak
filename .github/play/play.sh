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
prefix="$ARAK_HOME/bottles/Main/prefix"
steam="$prefix/drive_c/Program Files (x86)/Steam"
hand=$PRIVATE/../hand
# The sign-in has to outlive each command here, so the keychain is needed.
unset ARAK_NO_KEYCHAIN
failed=0
mkdir -p "$PRIVATE"

result() { # result name ok?
  if [ "$2" = 0 ]; then echo "ok      $1"; else echo "FAILED  $1"; echo "::warning title=Playing a game::$1"; failed=1; fi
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
  { "$hand" windows; "$hand" read; } > "$PRIVATE/$at.screen.txt" 2>&1
}
processes() { # processes name: what the system keeps about each of ours
  ps -axww -E -o pid=,ppid=,command= > "$PRIVATE/$1.ps.txt"
  python3 - > "$PRIVATE/$1.raw.txt" <<'PY'
import ctypes, subprocess
c = ctypes.CDLL(None)
for pid in map(int, subprocess.check_output(["ps", "-axo", "pid="]).split()):
    name = (ctypes.c_int * 3)(1, 49, pid)
    size = ctypes.c_size_t(1 << 20)
    raw = ctypes.create_string_buffer(size.value)
    if c.sysctl(name, 3, raw, ctypes.byref(size), None, 0) == 0 and b"WINE" in raw.raw[:size.value]:
        print(pid, raw.raw[:min(size.value, 6000)])
PY
}
lit() { # over a few seconds: games fade to black between scenes
  for _ in 1 2 3 4; do "$hand" lit && return; sleep 2; done
  return 1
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
play() { # play name tries: plays and looks at it every ten seconds
  arak play "$key" > "$PRIVATE/$1.txt" 2>&1 & local app=$! seen=1 i
  for i in $(seq "$2"); do
    sleep 10
    look "$1-$i"
    [ "$i" = 2 ] && processes "$1"
    kill -0 "$app" 2> /dev/null || break
    "$hand" tap "don't allow"
    # The game's own settings come first. The click also brings it forward.
    if shows "helltaker configuration"; then
      "$hand" tap "play!"
    elif shows helltaker; then
      # Past the first screens, and then enough to look at.
      seen=$((seen + 1))
      "$hand" key 36
      [ $seen -gt 8 ] && break
    fi
  done
  processes "$1-end"
  kill -0 "$app" 2> /dev/null && grep -q Playing "$PRIVATE/$1.txt" &&
    shows helltaker && ! shows "helltaker configuration" && lit
  local ok=$?
  stop "$app"
  mkdir -p "$PRIVATE/$1"
  find "$prefix/drive_c/users" -name "Player*.log" -exec cp {} "$PRIVATE/$1/" \;
  cp "$prefix"/drive_c/arak/logs/* "$PRIVATE/$1/" 2> /dev/null
  return $ok
}

running() { ps -axww -o command= | grep -v grep | grep -qi -- "$1"; }
closing() { # Arak goes, the game stays, and Steam follows the game
  arak play "$key" > "$PRIVATE/closing.txt" 2>&1 & local app=$! last
  for _ in $(seq 60); do sleep 5; grep -q Playing "$PRIVATE/closing.txt" && break; done
  kill -9 "$app"
  arak finish > "$PRIVATE/finish.txt" 2>&1 & last=$!
  sleep 20
  running helltaker.exe && running steam.exe && kill -0 "$last" || return 1
  pkill -i -f helltaker.exe
  for _ in $(seq 30); do sleep 3; kill -0 "$last" 2> /dev/null || break; done
  processes closing-end
  ! running steam.exe && ! running wineserver
}

swiftc -O "$here/hand.swift" -o "$hand" 2> "$PRIVATE/swiftc.txt"
result "build the hand" $?
"$hand" allowed
system_profiler SPDisplaysDataType | grep -E "Chipset|Metal" || true

arak setup > "$PRIVATE/setup.txt" 2>&1
result "set up Arak" $?

ok=1
for _ in 1 2 3 4; do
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
play direct 15
result "play it without the Steam client" $?

# The Windows client. Its interface hangs with fast sync, see Arak's notes.
configure settings.json "c['games']['$key']['withoutSteam'] = False"
configure bottles/Main/bottle.json "c['sync'] = 'none'"
arak component install steam > "$PRIVATE/steam-install.txt" 2>&1
arak steam > "$PRIVATE/steam-window.txt" 2>&1 & app=$!
ok=1
for i in $(seq 50); do
  sleep 20
  look "update-$i"
  [ "$i" = 3 ] && processes update
  # macOS asks on behalf of whatever started all this. Steam does not need it.
  "$hand" tap "don't allow"
  if shows "sign in to steam"; then ok=0; break; fi
  kill -0 $app 2> /dev/null || break
done
result "update the Windows client to its sign-in window, in one go" $ok
kill -0 $app 2> /dev/null || { arak steam > "$PRIVATE/steam-window-2.txt" 2>&1 & app=$!; sleep 90; }

signed_in() { grep -q '"RememberPassword"[[:space:]]*"1"' "$steam/config/loginusers.vdf" 2> /dev/null; }
sleep 5
"$hand" tap "don't allow"
sleep 2
"$hand" tap "account name" 30 && printf '%s\n' "$username" | "$hand" type
"$hand" tap "password" 30 && printf '%s\n' "$password" | "$hand" type
look login-filled
"$hand" key 36
ok=1
for i in $(seq 15); do
  sleep 8
  look "login-$i"
  if signed_in; then ok=0; break; fi
  "$hand" tap "don't allow"
  "$hand" tap "enter a code" && sleep 3 && look "login-$i-ask"
  if [ $((i % 4)) = 1 ]; then
    new_code | "$hand" type
    sleep 5
    look "login-$i-code"
  fi
done
result "sign in to the Windows client" $ok
sleep 30
look login-done
stop $app
configure bottles/Main/bottle.json "c['sync'] = 'msync'"
if [ $ok = 0 ]; then
  play steam 24
  result "play it through the Steam client" $?
  closing
  result "Steam closes after Arak and the game" $?
  # Known to go black. It can stay off until this says otherwise.
  arak bottle set Main --steam-overlay true
  if play overlay 24; then
    echo "note    Steam's overlay works with it"
  else
    echo "note    Steam's overlay still breaks it"
  fi
  arak bottle set Main --steam-overlay false
fi

cp -R "$steam/logs" "$PRIVATE/steam-logs" 2> /dev/null
cp "$steam/config/loginusers.vdf" "$PRIVATE/" 2> /dev/null
cp -R "$ARAK_HOME/logs" "$PRIVATE/arak-logs" 2> /dev/null
# GitHub's virtual graphics card can hang, and then nothing is drawn any more.
echo "graphics card hangs: $(cat "$ARAK_HOME"/logs/*.log | grep -c "GPU Hang")"
exit $failed
