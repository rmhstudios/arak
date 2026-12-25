#!/bin/bash
# Plays a game the way Arak does without and with the Windows Steam client.
. "$(dirname "$0")/common.sh"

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

prepare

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

fill_in "$steam"
ok=$?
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
