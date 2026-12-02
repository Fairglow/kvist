#!/usr/bin/env bash
# Stress the kvist-blad viewer integration tests under load to reproduce flakes.
set -u
cd /opt/proj/kvist

FILTERS="live_stdin_limit_is_inclusive_and_overflow_fails_without_losing_the_viewer live_stdin_quit_while_a_fast_producer_is_active_never_drains_the_pipe named_duplicate_and_wrapped_links_select_without_mode reload_preserves_position_policy_tabs_and_recomputes_search_and_links search_feedback_distinguishes_current_matches_even_in_reversed_source toggling_regex_recomputes_an_existing_query_without_an_extra_keystroke unicode_search_link_clicks_and_clipping_use_display_columns"

LOADERS=()
NPROC=$(nproc)
for i in $(seq 1 "$NPROC"); do
  python3 -c '
import sys
t0 = __import__("time").time()
while __import__("time").time() - t0 < 3600:
    pass
' &
  LOADERS+=($!)
done

trap 'kill "${LOADERS[@]}" 2>/dev/null; wait 2>/dev/null' EXIT

RUNS="${1:-15}"
FAILURES=0
for run in $(seq 1 "$RUNS"); do
  echo "=== stress run $run/$RUNS ==="
  sleep 3
  out=$(cargo nextest run --locked -p kvist-blad --test viewer --test-threads "$NPROC" --no-fail-fast -- "$FILTERS" 2>&1)
  status=$?
  echo "$out" | grep -E "FAIL \[|Summary|error\[" | head -25
  if [ $status -ne 0 ]; then
    FAILURES=$((FAILURES + 1))
    echo "!!! FAILURE CAPTURED on run $run; saving full log"
    echo "$out" > /workspace/blad_stress_fail_$run.log
  fi
done
echo "stress complete: $FAILURES failing run(s)"
wait 2>/dev/null
exit 0
