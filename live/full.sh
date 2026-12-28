#!/usr/bin/env bash
# Fills the table of open files of the whole system. Only for a machine that may break.
set -euo pipefail
set -m

if [ "${GITHUB_ACTIONS:-}" != true ] || [ "$(sysctl -n kern.hv_vmm_present)" != 1 ]; then
  echo "full.sh fills the table of open files of the whole system. It runs on a worker of GitHub, or with GITHUB_ACTIONS=true in a virtual Mac that is thrown away" >&2
  exit 1
fi

here=$(cd "$(dirname "$0")" && pwd)
work=$(mktemp -d)
guard=$here/../target/release/fileguard
limit=${LIMIT:-100000}
sudo sysctl "kern.maxfiles=$limit" "kern.maxfilesperproc=65536" kern.num_files
ulimit -n 65536
rustc --edition 2024 -O -o "$work/runaway" "$here/runaway.rs"
printf '#!/bin/sh\necho "$1 / $2" >> "$0.said"\n' > "$work/stand-in"
chmod +x "$work/stand-in"
mkfifo "$work/never"
exec 9<> "$work/never"
status=0
guarding=

# Starting the program sleep fails as long as the table is full.
rest() {
  read -rt "$1" -u 9 || true
}

# Everything that is needed while the table is full is a builtin of this shell.
begin() {
  name=$1
  shift
  log=$work/$name.log
  : > "$work/none"
  "${AS[@]}" "$guard" watch --settings "$work/none" --log "$log" --notify "$work/stand-in" "$@" > /dev/null &
  guarding=$!
  for _ in {1..200}; do
    if sudo grep -q 'watches as process' "$log" 2> /dev/null; then break; fi
    sleep 0.1
  done
}

wait_until_gone() {
  local tries=0
  while kill -0 "$1" 2> /dev/null; do
    tries=$((tries + 1))
    if [ "$tries" -gt 3000000 ]; then return 1; fi
  done
}

finish() {
  rest "${1:-2}"
  sudo pkill -TERM -x fileguard || true
  pkill -9 -x runaway || true
  pkill -9 -x perl || true
  wait "$guarding" || true
  echo "== $name"
  sudo cat "$log"
}

expect() {
  if sudo grep -qE -- "$1" "$log"; then
    echo "ok   $name: $2"
  else
    echo "::error::$name: $2"
    status=1
  fi
}

expect_not() {
  if sudo grep -qE -- "$1" "$log"; then
    echo "::error::$name: $2"
    status=1
  else
    echo "ok   $name: $2"
  fi
}

AS=(env)

# The table is full before the guard may act: only the last percent is the limit.
cp "$work/runaway" "$work/steady"
cp "$work/runaway" "$work/kept"
RUNAWAY="12000" "$work/steady" > /dev/null 2>&1 &
steady=$!
rest 1
begin full --warn 85% --end 99% --least 5% --never kept
RUNAWAY="8000" "$work/kept" > /dev/null 2>&1 &
kept=$!
rest 1
RUNAWAY="45000 0 4" bash -c 'exec "$0"' "$work/runaway" > "$work/full.out" 2>&1 &
culprit=$!
wait_until_gone "$culprit" || true
finish 14
if kill -0 "$steady" && kill -0 "$kept"; then
  echo "ok   full: spares the one that was large before and the one on the list"
else
  echo "::error::full: ended a program that it promised to spare"
  status=1
fi
kill -9 "$steady" "$kept"
expect 'asked to end: .*runaway' 'ends the culprit in a full table'
expect 'gone: .*runaway' 'sees that it is gone'
expect 'calm again' 'the table is free again'
grep -q 'Too many open files in system' "$work/full.out" && echo "ok   full: the table was really full" || { echo "::error::full: the table was never full"; status=1; }
grep -q 'Ended runaway' "$work/stand-in.said" && echo "ok   full: the notification came afterwards" || { echo "::error::full: no notification"; status=1; }

# The culprit is on the list and fills the table. Nobody else pays for it, also not in a full table.
begin listed --warn 20% --end 40% --least 5% --never kept
RUNAWAY="6000" "$work/steady" > /dev/null 2>&1 &
innocent=$!
rest 1
RUNAWAY="60000 0 2" "$work/kept" > "$work/listed.out" 2>&1 &
culprit=$!
rest 5
if kill -0 "$innocent" && kill -0 "$culprit"; then
  echo "ok   listed: ends nobody instead of the one on the list"
else
  echo "::error::listed: ended a program that is not the culprit"
  status=1
fi
kill -9 "$culprit" "$innocent"
pkill -9 -x kept || true
finish
expect 'nothing is ended: .* kept took the most' 'names the culprit'
expect_not 'asked to end|by force' 'ends nothing'
grep -q 'Too many open files in system' "$work/listed.out" && echo "ok   listed: the table was really full" || { echo "::error::listed: the table was never full"; status=1; }

# The one on the list took the most with several processes, each less than another program.
begin together --warn 20% --end 40% --least 5% --never kept
RUNAWAY="14000" "$work/steady" > /dev/null 2>&1 &
innocent=$!
rest 1
RUNAWAY="12000 0 4" "$work/kept" > /dev/null 2>&1 &
rest 5
if kill -0 "$innocent"; then
  echo "ok   together: ends nobody instead of the several on the list"
else
  echo "::error::together: ended a program that took less than the one on the list"
  status=1
fi
kill -9 "$innocent" || true
pkill -9 -x kept || true
finish
expect 'nothing is ended: .* kept and 3 others took the most' 'counts them together'
expect_not 'asked to end|by force' 'ends nothing'

# The table stays above the limit and nothing may be ended. That can last, so it has to cost little.
begin waiting --warn 20% --end 40% --least 5% --never kept
RUNAWAY="60000" "$work/kept" > /dev/null 2>&1 &
culprit=$!
rest 3
guard_pid=$(pgrep -x fileguard | head -n 1)
seconds() {
  ps -o time= -p "$guard_pid" | awk -F '[:.]' '{ print ($1 * 60 + $2) * 100 + $3 }'
}
before=$(seconds)
rest 30
used=$(($(seconds) - before))
kill -9 "$culprit"
finish
expect 'nothing is ended: .* kept took the most' 'names the culprit'
if [ "$used" -lt 100 ]; then
  echo "ok   waiting: used $used hundredths of a second in 30 seconds"
else
  echo "::error::waiting: used $used hundredths of a second in 30 seconds"
  status=1
fi

# The usual limits, against several processes that ignore a polite request.
begin deaf --warn 20% --end 40% --least 5%
(
  trap '' TERM
  RUNAWAY="60000 15000 2" exec "$work/runaway"
) > "$work/deaf.out" 2>&1 &
culprit=$!
wait_until_gone "$culprit" || true
finish
expect 'asked to end: .*runaway' 'asks first'
expect 'ending by force: .*did not end in time' 'then uses force'
if [ "$(sudo grep -c 'asked to end' "$log")" -le 2 ]; then
  echo "ok   deaf: asks each of the two once"
else
  echo "::error::deaf: asked more than once"
  status=1
fi
expect 'calm again' 'the table is free again'
grep -q 'Too many open files in system' "$work/deaf.out" && { echo "::error::deaf: the table became full"; status=1; } || echo "ok   deaf: the table never became full"

# Many processes that each stay small.
begin herd --warn 20% --end 40% --least 5%
RUNAWAY="1500 0 60" "$work/runaway" > /dev/null 2>&1 &
rest 5
open=$(sysctl -n kern.num_files)
finish
expect 'more of the same group' 'ends a group that did it together'
if [ "$open" -lt 40000 ]; then
  echo "ok   herd: the table is below the limit again"
else
  echo "::error::herd: $open files are still open"
  status=1
fi

# A process that passes its files on: they close with the last of the family.
begin fork --warn 20% --end 40% --least 5%
perl -e '
  my @open;
  sub take { for (1 .. $_[0]) { open(my $file, "<", "/dev/null") or last; push @open, $file } }
  take(35000);
  for (1 .. 5) { last unless fork }
  take(3000);
  sleep 600' &
culprit=$!
wait_until_gone "$culprit" || true
rest 2
left=$(pgrep -x perl || true)
finish
expect '^[^ ]* asked to end: .* perl' 'asks the family'
if [ -n "$left" ]; then
  echo "::error::fork: a member of the family is left"
  status=1
else
  echo "ok   fork: ends the whole family"
fi

# A culprit that is started again each time.
begin again --warn 20% --end 40% --least 5%
( for _ in 1 2 3 4 5; do RUNAWAY="60000 0 1" "$work/runaway" > /dev/null 2>&1 || true; done ) &
wait $! || true
finish
if [ "$(sudo grep -c '^[^ ]* gone: ' "$log")" -ge 5 ]; then
  echo "ok   again: ends it each time"
else
  echo "::error::again: did not end it each time"
  status=1
fi

# A culprit of another user is named as far as possible, and nothing else is ended.
begin other --warn 20% --end 40% --least 5%
RUNAWAY="6000" "$work/steady" > /dev/null 2>&1 &
innocent=$!
rest 1
as_root() {
  sudo bash -c "ulimit -n 65536; RUNAWAY='60000 0 1' '$work/runaway' > /dev/null 2>&1 & echo \$! > '$work/other.pid'"
}
as_root
rest 4
finish
expect 'nothing is ended: processes of the system or of other users' 'says that nothing may be ended, and whose it is'
expect_not 'asked to end|by force' 'ends nothing else'
kill -9 "$innocent"
grep -q 'Not by a program of yours' "$work/stand-in.said" && echo "ok   other: says whose it is" || { echo "::error::other: does not say whose it is"; status=1; }

# The administrator sees it, and still ends nothing of the system.
AS=(sudo)
sudo kill -9 "$(cat "$work/other.pid")"
rest 1
begin administrator --warn 20% --end 40% --least 5%
as_root
rest 3
finish
expect 'runaway' 'the administrator sees who it is'
expect 'it belongs to the system' 'says why it is not ended'
expect_not 'asked to end|by force' 'ends nothing of the system'
sudo kill -9 "$(cat "$work/other.pid")"

# The administrator ends a program of a user.
begin user --warn 20% --end 40% --least 5%
RUNAWAY="60000 0 1" "$work/runaway" > /dev/null 2>&1 &
culprit=$!
wait_until_gone "$culprit" || true
finish
expect 'gone: .*runaway' 'the administrator ends a program of a user'

exit "$status"
