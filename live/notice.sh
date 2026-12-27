#!/usr/bin/env bash
# Shows real notifications, answers the question of macOS and takes pictures of the screen.
set -euo pipefail

if [ "${GITHUB_ACTIONS:-}" != true ] || [ "$(sysctl -n kern.hv_vmm_present)" != 1 ]; then
  echo "notice.sh shows notifications. It runs on a worker of GitHub, or with GITHUB_ACTIONS=true in a virtual Mac that is thrown away" >&2
  exit 1
fi

pictures=$1
mkdir -p "$pictures"
guard=$(cd "$(dirname "$0")/.." && pwd)/target/release/fileguard
application="$HOME/Library/Application Support/fileguard/fileguard.app"
domain=gui/$(id -u)

picture() {
  screencapture -x "$pictures/$1.png"
}

show() {
  local status=0
  "$application/Contents/MacOS/fileguard" notice --wait 5 'virtual machine of Docker opened 61,204 files' '98,310 of 491,520 are in use.' || status=$?
  echo "$status"
}

# Workers have the notification center switched off.
launchctl enable "$domain/com.apple.notificationcenterui.agent"
launchctl bootstrap "$domain" /System/Library/LaunchAgents/com.apple.notificationcenterui.plist || true
open -g /System/Library/CoreServices/NotificationCenter.app || true
sleep 5
pgrep -fl NotificationCenter || true

"$guard" on
sleep 5
picture 1-question
echo "without an answer: $(show)"
picture 2-undecided
"$guard" status || true
# The buttons of a notification only appear below the pointer: Options, and in its menu Allow.
point() {
  osascript -l JavaScript - "$@" <<'SCRIPT' || true
ObjC.import('CoreGraphics')
function run(words) {
  const at = { x: Number(words[1]), y: Number(words[2]) }
  const kinds = words[0] === 'move' ? [5] : [5, 1, 2]
  for (const kind of kinds) {
    $.CGEventPost(0, $.CGEventCreateMouseEvent(null, kind, at, 0))
    delay(0.2)
  }
}
SCRIPT
}
point move 836 80
point move 840 84
sleep 1
picture 3-pointer
point click 957 95
sleep 1
picture 3-menu
osascript -e 'tell application "System Events" to key code 125' -e 'delay 0.3' -e 'tell application "System Events" to key code 36' || true
sleep 3
picture 3-answered
echo "after the answer: $(show)"
sleep 1
picture 4-shown
"$guard" status || true
log show --last 2m --predicate 'process == "usernoted"' --style compact | grep fileguard | cut -c1-260 | tail -30 || true
"$guard" off
