#!/usr/bin/env bash
# Fills the table of open files of the whole system. Only for a machine that may break.
# full.sh [directory for the logs [scenario...]]
#
# The software of a worker of GitHub breaks when the table is full for more than a few seconds, and
# the job then hangs without a log. So the scenario limit, which keeps it full, only runs by name.
set -euo pipefail
set -m

if [ "${GITHUB_ACTIONS:-}" != true ] || [ "$(sysctl -n kern.hv_vmm_present)" != 1 ]; then
  echo "full.sh fills the table of open files of the whole system. It runs on a worker of GitHub, or with GITHUB_ACTIONS=true in a virtual Mac that is thrown away" >&2
  exit 1
fi

here=$(cd "$(dirname "$0")" && pwd)
work=$(mktemp -d)
mkfifo "$work/never"
exec 9<> "$work/never"
# In a full table a redirection to a file fails, and then its command does not run.
exec 8> /dev/null
status=0

# Starting the program sleep fails as long as the table is full.
rest() {
  read -rt "$1" -u 9 || true
}

calm() {
  local open
  for _ in {1..30}; do
    open=$(sysctl -n kern.num_files 2> /dev/null) || open=
    if [ -n "$open" ] && [ "$open" -lt 15000 ]; then return; fi
    rest 1
  done
  echo "::error::the table is not free again: ${open:-unknown} files are open"
  return 1
}

# Every scenario is a process of its own, with a limit that works in a full table too.
if [ "${1:-}" != --scenario ]; then
  logs=${1:-$work/logs}
  mkdir -p "$logs"
  logs=$(cd "$logs" && pwd)
  if [ $# -gt 0 ]; then shift; fi
  if [ $# -eq 0 ]; then
    set -- full listed together waiting deaf herd fork again other administrator user
  fi
  sudo sysctl "kern.maxfiles=${LIMIT:-100000}" "kern.maxfilesperproc=65536" kern.num_files
  if [ -z "${TOOLS:-}" ]; then
    export TOOLS=$work
    rustc --edition 2024 -O -o "$TOOLS/runaway" "$here/runaway.rs"
    rustc --edition 2024 -O -o "$TOOLS/limit" "$here/limit.rs"
  fi
  for name in "$@"; do
    calm
    seconds=90
    if [ "$name" = limit ]; then seconds=12; fi
    started=$SECONDS
    "$here/full.sh" --scenario "$name" "$work/ready-$name" > "$logs/$name.log" 2>&1 &
    scenario=$!
    sudo "$TOOLS/limit" "$seconds" "$scenario" "$work/ready-$name" runaway steady kept perl fileguard &
    limit=$!
    result=0
    wait "$scenario" 2>&8 || result=$?
    wait "$limit" || true
    grep '^ok\|^::error' "$logs/$name.log" || true
    if [ "$name" = limit ]; then
      if [ "$result" = 137 ] && calm && ! pgrep -x 'kept|fileguard'; then
        echo "ok   limit: a scenario that hangs in a full table is ended"
      else
        echo "::error::limit: a scenario that hangs is not ended, result $result"
        status=1
      fi
    elif [ "$result" != 0 ]; then
      echo "::error::$name: result $result after $((SECONDS - started)) seconds"
      cat "$logs/$name.log"
      status=1
    fi
  done
  exit "$status"
fi

scenario=$2
until [ -e "$3" ]; do rest 1; done
guard=$here/../target/release/fileguard
ulimit -n 65536
# shellcheck disable=SC2016 # for the shell that runs it
printf '#!/bin/sh\necho "$1 / $2" >> "$0.said"\n' > "$work/stand-in"
chmod +x "$work/stand-in"
for name in runaway steady kept; do
  cp "$TOOLS/runaway" "$work/$name"
done
groups=()
guarding=
AS=(env)

step() {
  echo "-- $SECONDS s: $*"
}

# Everything that is needed while the table is full is a builtin of this shell.
begin() {
  step begin "$@"
  log=$work/$scenario.log
  : > "$work/none"
  "${AS[@]}" "$guard" watch --settings "$work/none" --log "$log" --notify "$work/stand-in" "$@" > /dev/null &
  guarding=$!
  for _ in {1..200}; do
    if sudo grep -q 'watches as process' "$log" 2> /dev/null; then return; fi
    sleep 0.1
  done
  echo "::error::$scenario: the guard did not start"
  exit 1
}

# take <program> <files> [<files a second> [<processes>]]
take() {
  local program=$1
  shift
  step take "$program" "$@"
  RUNAWAY="$*" "$work/$program" > "$work/$program.out" 2>&1 &
  taken=$!
  groups+=("$taken")
}

wait_until_gone() {
  local until=$((SECONDS + 40))
  step wait for "$1"
  while kill -0 "$1" 2>&8; do
    if [ "$SECONDS" -gt "$until" ]; then
      echo "::error::$scenario: the culprit is still there"
      status=1
      return
    fi
  done
}

# Ends all processes of each one that was started. A program such as pkill may not start here.
clear_all() {
  step clear
  for group in ${groups[@]+"${groups[@]}"}; do
    kill -9 -- "-$group" 2>&8 || true
    wait "$group" 2>&8 || true
  done
  groups=()
}

finish() {
  rest "${1:-2}"
  step stop the guard
  if [ "${AS[0]}" = env ]; then
    kill -TERM "$guarding" || true
  else
    until sudo pkill -TERM -x fileguard; do rest 1; done
  fi
  wait "$guarding" || true
  clear_all
  calm
  echo "== $scenario"
  sudo cat "$log"
}

ok() {
  echo "ok   $scenario: $1"
}

wrong() {
  echo "::error::$scenario: $1"
  status=1
}

expect() {
  if sudo grep -qE -- "$1" "$log"; then ok "$2"; else wrong "not so: $2"; fi
}

expect_not() {
  if sudo grep -qE -- "$1" "$log"; then wrong "not so: $2"; else ok "$2"; fi
}

expect_said() {
  if grep -q "$1" "$work/stand-in.said"; then ok "$2"; else wrong "not so: $2"; fi
}

as_root() {
  step take as root
  sudo bash -c "ulimit -n 65536; RUNAWAY='60000 0 1' '$work/runaway' > /dev/null 2>&1 & echo \$! > '$work/other.pid'"
}

full='Too many open files in system'
usual=(--warn 20% --end 40% --least 5%)

case $scenario in
  # Hangs on purpose, to prove that the limit works.
  limit)
    begin --warn 20%
    take kept 60000 0 2
    step hang
    while :; do rest 60; done
    ;;

  # The table is full before the guard may act: only the last percent is the limit.
  full)
    take steady 12000
    steady=$taken
    rest 1
    begin --warn 85% --end 99% --least 5% --never kept
    take kept 8000
    kept=$taken
    rest 1
    take runaway 45000 0 4
    # Which of the four are left when the table is free again differs each time.
    rest 14
    if kill -0 "$steady" && kill -0 "$kept"; then
      ok "spares the one that was large before and the one on the list"
    else
      wrong "ended a program that it promised to spare"
    fi
    finish
    expect 'asked to end: .*runaway' 'ends the culprit in a full table'
    expect 'gone: .*runaway' 'sees that it is gone'
    expect 'calm again' 'the table is free again'
    if grep -q "$full" "$work/runaway.out"; then ok "the table was really full"; else wrong "the table was never full"; fi
    expect_said 'Ended runaway' 'the notification came afterwards'
    ;;

  # The culprit is on the list and fills the table. Nobody else pays for it, also not in a full table.
  listed)
    begin "${usual[@]}" --never kept
    take steady 6000
    innocent=$taken
    rest 1
    take kept 60000 0 2
    rest 2
    if kill -0 "$innocent" && kill -0 "$taken"; then
      ok "ends nobody instead of the one on the list"
    else
      wrong "ended a program that is not the culprit"
    fi
    clear_all
    finish
    expect 'nothing is ended: .* kept (and 1 other )?took the most' 'names the culprit'
    expect_not 'asked to end|by force' 'ends nothing'
    if grep -q "$full" "$work/kept.out"; then ok "the table was really full"; else wrong "the table was never full"; fi
    ;;

  # The one on the list took the most with several processes, each less than another program.
  together)
    begin "${usual[@]}" --never kept
    take steady 14000
    innocent=$taken
    rest 1
    take kept 12000 0 4
    rest 5
    if kill -0 "$innocent"; then
      ok "ends nobody instead of the several on the list"
    else
      wrong "ended a program that took less than the one on the list"
    fi
    clear_all
    finish
    expect 'nothing is ended: .* kept and [123] others? took the most' 'counts them together'
    expect_not 'asked to end|by force' 'ends nothing'
    ;;

  # The table stays above the limit and nothing may be ended. That can last, so it has to cost little.
  waiting)
    begin "${usual[@]}" --never kept
    take kept 60000
    rest 3
    seconds() {
      ps -o time= -p "$guarding" | awk -F '[:.]' '{ print ($1 * 60 + $2) * 100 + $3 }'
    }
    before=$(seconds)
    rest 30
    used=$(($(seconds) - before))
    clear_all
    finish
    expect 'nothing is ended: .* kept took the most' 'names the culprit'
    message="used $used hundredths of a second in 30 seconds"
    if [ "$used" -lt 100 ]; then ok "$message"; else wrong "$message"; fi
    ;;

  # The usual limits, against several processes that ignore a polite request.
  deaf)
    begin "${usual[@]}"
    (
      trap '' TERM
      RUNAWAY="60000 15000 2" exec "$work/runaway"
    ) > "$work/deaf.out" 2>&1 &
    culprit=$!
    groups+=("$culprit")
    wait_until_gone "$culprit"
    finish
    expect 'asked to end: .*runaway' 'asks first'
    expect 'ending by force: .*did not end in time' 'then uses force'
    if [ "$(sudo grep -c 'asked to end' "$log")" -le 2 ]; then ok "asks each of the two once"; else wrong "asked more than once"; fi
    expect 'calm again' 'the table is free again'
    if grep -q "$full" "$work/deaf.out"; then wrong "the table became full"; else ok "the table never became full"; fi
    ;;

  # Many processes that each stay small.
  herd)
    begin "${usual[@]}"
    take runaway 1500 0 60
    rest 5
    open=$(sysctl -n kern.num_files)
    finish
    expect 'more of the same group' 'ends a group that did it together'
    if [ "$open" -lt 40000 ]; then ok "the table is below the limit again"; else wrong "$open files are still open"; fi
    ;;

  # A process that passes its files on: they close with the last of the family.
  fork)
    begin "${usual[@]}"
    perl -e '
      my @open;
      sub take { for (1 .. $_[0]) { open(my $file, "<", "/dev/null") or last; push @open, $file } }
      take(35000);
      for (1 .. 5) { last unless fork }
      take(3000);
      sleep 60' &
    culprit=$!
    groups+=("$culprit")
    wait_until_gone "$culprit"
    rest 2
    left=$(pgrep -x perl || true)
    finish
    expect '^[^ ]* asked to end: .* perl' 'asks the family'
    if [ -n "$left" ]; then wrong "a member of the family is left"; else ok "ends the whole family"; fi
    ;;

  # A culprit that is started again each time.
  again)
    begin "${usual[@]}"
    (for _ in 1 2 3 4 5; do RUNAWAY="60000 0 1" "$work/runaway" > /dev/null 2>&1 || true; done) &
    groups+=("$!")
    wait_until_gone "$!"
    finish
    if [ "$(sudo grep -c '^[^ ]* gone: ' "$log")" -ge 5 ]; then ok "ends it each time"; else wrong "did not end it each time"; fi
    ;;

  # A culprit of another user is named as far as possible, and nothing else is ended.
  other)
    begin "${usual[@]}"
    take steady 6000
    rest 1
    as_root
    rest 4
    if kill -0 "$taken"; then ok "spares the innocent one"; else wrong "ended the innocent one"; fi
    sudo kill -9 "$(cat "$work/other.pid")"
    finish
    expect 'nothing is ended: processes of the system or of other users' 'says that nothing may be ended, and whose it is'
    expect_not 'asked to end|by force' 'ends nothing else'
    expect_said 'Not by a program of yours' 'says whose it is'
    ;;

  # The administrator sees it, and still ends nothing of the system.
  administrator)
    AS=(sudo)
    begin "${usual[@]}"
    as_root
    rest 3
    if sudo kill -9 "$(cat "$work/other.pid")"; then ok "it still runs"; else wrong "it was ended"; fi
    finish
    expect 'runaway' 'the administrator sees who it is'
    expect 'it belongs to the system' 'says why it is not ended'
    expect_not 'asked to end|by force' 'ends nothing of the system'
    ;;

  # The administrator ends a program of a user.
  user)
    AS=(sudo)
    begin "${usual[@]}"
    take runaway 60000 0 1
    wait_until_gone "$taken"
    finish
    expect 'gone: .*runaway' 'the administrator ends a program of a user'
    ;;

  *)
    echo "there is no scenario $scenario" >&2
    exit 2
    ;;
esac

exit "$status"
