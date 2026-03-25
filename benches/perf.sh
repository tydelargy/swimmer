#!/usr/bin/env bash
# perf.sh — measure hardware performance counters for a benchmark group
#
# Wraps the bench binary with `perf stat` so you can see cache misses,
# instruction counts, and cycle counts per benchmark group.
#
# Usage:
#   ./benches/perf.sh <filter> [OPTIONS]
#
# Options:
#   -e EVENTS    Comma-separated perf events to collect
#                Default: instructions,cycles,cache-misses,cache-references,
#                         L1-icache-load-misses,L1-dcache-load-misses
#   -t SECONDS   How long to run each benchmark in profile mode (default: 5)
#   -s SUITE     Force a specific suite binary (baseline|concurrent|payload)
#                Auto-detected from filter prefix if omitted
#   -h           Show this help
#
# Examples:
#   ./benchmarks/perf.sh writer_throughput_32_readers
#   ./benchmarks/perf.sh writer_throughput_16_readers -e instructions,L1-icache-load-misses
#   ./benchmarks/perf.sh write_rate_impact -t 10
#   ./benchmarks/perf.sh payload_64B -s payload
#
# Notes:
#   - Requires perf (linux-tools-$(uname -r) or equivalent)
#   - perf_event_paranoid must be ≤ 0; this script tries `sudo` to lower it
#     if needed. To set permanently: echo -1 | sudo tee /proc/sys/kernel/perf_event_paranoid
#   - Uses criterion's --profile-time mode: the benchmark runs continuously
#     for SECONDS seconds without statistical collection, giving a clean
#     signal for perf with minimal framework overhead.

set -euo pipefail

# ── Defaults ──────────────────────────────────────────────────────────────────

DEFAULT_EVENTS="instructions,cycles,cache-misses,cache-references,L1-icache-load-misses,L1-dcache-load-misses"
DEFAULT_SECS=5

# ── Arg parsing ───────────────────────────────────────────────────────────────

usage() {
    sed -n '2,/^set -/p' "$0" | grep '^#' | sed 's/^# \?//'
    exit "${1:-0}"
}

FILTER=""
EVENTS="$DEFAULT_EVENTS"
SECS="$DEFAULT_SECS"
FORCE_SUITE=""

while [[ $# -gt 0 ]]; do
    case "$1" in
        -e) EVENTS="$2";      shift 2 ;;
        -t) SECS="$2";        shift 2 ;;
        -s) FORCE_SUITE="$2"; shift 2 ;;
        -h|--help) usage 0 ;;
        -*) echo "Unknown option: $1" >&2; usage 1 ;;
        *)  FILTER="$1"; shift ;;
    esac
done

if [[ -z "$FILTER" ]]; then
    echo "Error: filter required." >&2
    usage 1
fi

# ── Auto-detect suite ─────────────────────────────────────────────────────────

detect_suite() {
    case "$1" in
        baseline_*)                                        echo "baseline"   ;;
        writer_throughput_*|reader_throughput_*|\
        write_rate_impact_*|realistic_read_rates_*)        echo "concurrent" ;;
        payload_*)                                         echo "payload"    ;;
        *)                                                 echo "concurrent" ;;
    esac
}

SUITE="${FORCE_SUITE:-$(detect_suite "$FILTER")}"

# ── perf_event_paranoid check ─────────────────────────────────────────────────

PARANOID=$(cat /proc/sys/kernel/perf_event_paranoid 2>/dev/null || echo "99")
ORIGINAL_PARANOID="$PARANOID"

if (( PARANOID > 0 )); then
    echo "perf_event_paranoid=$PARANOID — trying sudo to lower to -1..."
    if sudo sh -c 'echo -1 > /proc/sys/kernel/perf_event_paranoid' 2>/dev/null; then
        echo "  ok — will restore $ORIGINAL_PARANOID on exit"
        trap 'sudo sh -c "echo $ORIGINAL_PARANOID > /proc/sys/kernel/perf_event_paranoid" 2>/dev/null || true' EXIT
    else
        echo "  sudo failed. perf may report 'Access denied'."
        echo "  Fix: echo -1 | sudo tee /proc/sys/kernel/perf_event_paranoid"
    fi
fi

# ── Build ─────────────────────────────────────────────────────────────────────

echo ""
echo "==> Building $SUITE bench binary..."
BENCH_BIN=$(cargo bench --bench "$SUITE" --no-run 2>&1 \
    | grep -oP 'target/release/deps/\K'"$SUITE"'-[a-f0-9]+(?=\))')

if [[ -z "$BENCH_BIN" ]]; then
    echo "Error: could not find bench binary for suite '$SUITE'" >&2
    exit 1
fi

echo "    target/release/deps/$BENCH_BIN"

# ── Run perf stat ─────────────────────────────────────────────────────────────

echo ""
echo "==> perf stat"
echo "    filter  : $FILTER"
echo "    events  : $EVENTS"
echo "    duration: ${SECS}s per benchmark (--profile-time)"
echo ""

perf stat -e "$EVENTS" -- \
    "./target/release/deps/$BENCH_BIN" \
    --bench --profile-time "$SECS" \
    "$FILTER"
