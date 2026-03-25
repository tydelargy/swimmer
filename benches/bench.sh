#!/usr/bin/env bash
# bench.sh — run swimmer benchmarks
#
# Usage:
#   ./benches/bench.sh [SUITE|FILTER] [-- CRITERION_ARGS]
#
# Suites (run an entire file):
#   baseline    single-threaded no-contention latency
#   concurrent  throughput, write-rate impact, realistic polling
#   payload     payload size scaling (8 B – 256 B)
#
# Filters (run matching groups across all suites):
#   Any string is passed as a criterion filter. Prefix-matches work well.
#   e.g.  writer_throughput_32   matches writer_throughput_32_readers
#         write_rate_impact       matches all write_rate_impact_* groups
#         payload_64              matches payload_64B
#
# Examples:
#   ./benchmarks/bench.sh                              # run everything
#   ./benchmarks/bench.sh baseline                     # baseline suite only
#   ./benchmarks/bench.sh concurrent                   # all concurrent scenarios
#   ./benchmarks/bench.sh payload                      # payload scaling only
#   ./benchmarks/bench.sh writer_throughput_32_readers # one group
#   ./benchmarks/bench.sh concurrent -- --measurement-time 20
#   ./benchmarks/bench.sh -- --measurement-time 0.5    # quick smoke run

set -euo pipefail

# Separate our args from pass-through criterion args
SUITE_OR_FILTER=""
EXTRA_ARGS=()
while [[ $# -gt 0 ]]; do
    case "$1" in
        --) shift; EXTRA_ARGS=("$@"); break ;;
        -*) EXTRA_ARGS+=("$1"); shift ;;
        *)  SUITE_OR_FILTER="$1"; shift ;;
    esac
done

SUITES=(baseline concurrent payload)
is_suite() {
    for s in "${SUITES[@]}"; do [[ "$1" == "$s" ]] && return 0; done
    return 1
}

run_suite() {
    local suite="$1"
    local filter="$2"
    local extra=("${@:3}")
    local cmd=(cargo bench --bench "$suite")
    if [[ -n "$filter" ]]; then
        cmd+=(-- "$filter" "${extra[@]}")
    elif [[ ${#extra[@]} -gt 0 ]]; then
        cmd+=(-- "${extra[@]}")
    fi
    echo ""
    echo "▶ ${cmd[*]}"
    "${cmd[@]}"
}

if [[ -z "$SUITE_OR_FILTER" ]]; then
    # No arg: run all suites
    for suite in "${SUITES[@]}"; do
        run_suite "$suite" "" "${EXTRA_ARGS[@]+"${EXTRA_ARGS[@]}"}"
    done
elif is_suite "$SUITE_OR_FILTER"; then
    # Named suite
    run_suite "$SUITE_OR_FILTER" "" "${EXTRA_ARGS[@]+"${EXTRA_ARGS[@]}"}"
else
    # Criterion filter: run all suites with the filter (non-matching suites exit fast)
    for suite in "${SUITES[@]}"; do
        run_suite "$suite" "$SUITE_OR_FILTER" "${EXTRA_ARGS[@]+"${EXTRA_ARGS[@]}"}"
    done
fi
