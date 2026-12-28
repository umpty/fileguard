#!/usr/bin/env bash
# Turns the real service on and off, for this user and for the administrator.
set -euo pipefail

if [ "${GITHUB_ACTIONS:-}" != true ] || [ "$(sysctl -n kern.hv_vmm_present)" != 1 ]; then
  echo "service.sh changes what this Mac starts. It runs on a worker of GitHub, or with GITHUB_ACTIONS=true in a virtual Mac that is thrown away" >&2
  exit 1
fi

work=$(mktemp -d)
cp "$(dirname "$0")/../target/release/fileguard" "$work/fileguard"
guard=$work/fileguard
label=io.github.umpty.fileguard

process() {
  "$@" status --json | jq -r '.pid // empty' || true
}

check() {
  local before after
  "$@" status && return 1
  "$@" on --dry-run
  "$@" on
  "$@" status
  before=$(process "$@")
  test -n "$before"
  sudo kill -9 "$before"
  for _ in {1..150}; do
    after=$(process "$@")
    if [ -n "$after" ]; then break; fi
    sleep 0.2
  done
  test -n "$after" && test "$after" != "$before"
  echo "ok   comes back after a crash"
  "$@" off --dry-run
  "$@" off
  "$@" status && return 1
  "$@" off | grep 'off already' > /dev/null
  echo "ok   on and off"
}

# Workers show no notifications, and status names that as a problem.
own="Library/Application Support/fileguard"
mkdir -p "$HOME/$own"
echo 'notify = off' > "$HOME/$own/settings"
sudo mkdir -p "/$own"
echo 'notify = off' | sudo tee "/$own/settings" > /dev/null

check "$guard"
test ! -e "$HOME/Library/LaunchAgents/$label.plist"
grep -q 'watches as process' "$HOME/Library/Logs/fileguard/guard.log"

check sudo "$guard"
sudo test ! -e "/Library/LaunchDaemons/$label.plist"
sudo test ! -e "/$own/fileguard"
if pgrep -fl 'fileguard notice'; then
  echo "::error::a notification still waits after off"
  exit 1
fi

# As Homebrew does it: a link to a directory with the version in its name, and the old one is removed.
mkdir "$work/1" "$work/2"
mv "$guard" "$work/1/fileguard"
ln -s 1/fileguard "$guard"
"$guard" on
grep -q "<string>$guard</string>" "$HOME/Library/LaunchAgents/$label.plist"
first=$(process "$guard")
cp "$work/1/fileguard" "$work/2/fileguard"
ln -sfn 2/fileguard "$guard"
rm -r "$work/1"
printf 'notify = off\nwarn = 11,111\n' > "$HOME/$own/settings"
log=$HOME/Library/Logs/fileguard/guard.log
for _ in {1..150}; do
  if grep -q 'changed: warn at 11,111' "$log" && lsof -a -p "$first" -d txt | grep "$work/2/fileguard" > /dev/null; then break; fi
  sleep 0.2
done
grep -q 'changed: warn at 11,111' "$log"
"$guard" status
test "$(process "$guard")" = "$first"
lsof -a -p "$first" -d txt | grep "$work/2/fileguard" > /dev/null
echo "ok   takes over a new version and new settings in the same process"
"$guard" off
