#!/usr/bin/env bash
# Shows real notifications, answers the question of macOS and takes pictures of the screen.
set -euo pipefail

if [ "${GITHUB_ACTIONS:-}" != true ]; then
  echo "notice.sh shows notifications and runs on a worker of GitHub only" >&2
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
osascript <<'SCRIPT' || true
tell application "System Events" to tell process "NotificationCenter"
  set said to ""
  repeat with thing in (entire contents of window 1)
    try
      repeat with one in (actions of thing)
        set said to said & (description of one) & ", "
        if description of one is "Allow" then
          perform one
          return "allowed"
        end if
      end repeat
    end try
  end repeat
  return "not found among " & said
end tell
SCRIPT
sleep 3
picture 3-answered
echo "after the answer: $(show)"
sleep 1
picture 4-shown
log show --last 2m --predicate 'process == "usernoted"' --style compact | grep fileguard | cut -c1-260 | tail -30 || true
"$guard" off
