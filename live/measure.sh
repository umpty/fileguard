#!/usr/bin/env bash
# Measures the budgets of docs/brief.md with limits that are given to the guard. Opens 6,000 files.
set -euo pipefail

if [ "$(sysctl -n kern.hv_vmm_present)" != 1 ]; then
  echo "measure.sh starts a guard that ends programs, so it only runs in a virtual Mac" >&2
  exit 1
fi

here=$(cd "$(dirname "$0")" && pwd)
guard=$here/../target/release/fileguard
work=$(mktemp -d)
trap 'kill "${watching:-}" "${culprit:-}" 2> /dev/null; rm -rf "$work"' EXIT
seconds=${SECONDS_TO_WATCH:-60}

perl -MTime::HiRes=time -e '
  my @took;
  for (1 .. 100) { my $start = time; system("$ARGV[0] --version > /dev/null") == 0 or die; push @took, time - $start }
  @took = sort { $a <=> $b } @took;
  printf "start: median %.1f ms, 99th of 100 %.1f ms\n", 1000 * $took[50], 1000 * $took[98]' "$guard"

"$guard" watch --notify off --settings "$work/none" --log "$work/calm.log" &
watching=$!
sleep 2
before=$(ps -o time= -p "$watching")
sleep "$seconds"
after=$(ps -o time= -p "$watching")
echo "calm: processor time $before to $after in $seconds s"
footprint "$watching" | grep -i 'footprint:' | head -n 1
ps -o rss= -p "$watching" | awk '{ printf "resident: %.1f MB\n", $1 / 1024 }'
kill "$watching"
wait "$watching" || true

rustc --edition 2024 -O -o "$work/runaway" "$here/runaway.rs"
ulimit -n 8000
for _ in 1 2 3 4 5; do
  open=$("$guard" list --json --top 0 | perl -ne '/"open":(\d+)/ and print $1')
  "$guard" watch --notify off --settings "$work/none" --log "$work/fast.log" --warn $((open + 1000)) --end $((open + 3000)) --least 1000 &
  watching=$!
  sleep 1.5
  RUNAWAY="6000" "$work/runaway" > /dev/null &
  culprit=$!
  wait "$culprit" 2> /dev/null || true
  sleep 0.3
  kill "$watching"
  wait "$watching" || true
done
grep -E 'more each second|asked to end|by force|gone' "$work/fast.log"
