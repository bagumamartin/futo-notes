#!/usr/bin/env bash
# Run splade_bench with RSS polling. Args: pass through to the bench.
# Reports peak RSS (KB) from /proc/<pid>/status alongside the bench JSON.
set -euo pipefail
BENCH=target/release/examples/splade_bench
$BENCH "$@" &
PID=$!
peak=0
while kill -0 "$PID" 2>/dev/null; do
  # VmRSS is real resident set in KB (more reliable than `time -v` ru_maxrss).
  rss=$(awk '/^VmRSS:/ {print $2}' "/proc/$PID/status" 2>/dev/null || echo 0)
  if [[ -n "$rss" && "$rss" -gt "$peak" ]]; then
    peak=$rss
  fi
  sleep 0.1
done
wait "$PID"
echo "PEAK_VMRSS_KB=$peak" >&2
