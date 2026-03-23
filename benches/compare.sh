#!/usr/bin/env bash
# compare.sh — side-by-side perf stat comparison of two benchmark groups
#
# Runs each filter with `perf stat` and prints both result blocks so you can
# compare hardware counter totals (cache misses, i-cache misses, etc.) directly.
#
# Usage:
#   ./benches/compare.sh <filter-a> <filter-b> [OPTIONS]
#
# Options:
#   -e EVENTS    Comma-separated perf events (same as perf.sh)
#                Default: instructions,cycles,cache-misses,cache-references,
#                         L1-icache-load-misses,L1-dcache-load-misses
#   -t SECONDS   Profile duration per group (default: 5)
#   -s SUITE     Force suite for both filters (auto-detected if omitted)
#   -h           Show this help
#
# Examples:
#   ./benchmarks/compare.sh writer_throughput_16_readers writer_throughput_32_readers
#   ./benchmarks/compare.sh writer_throughput_16 writer_throughput_32 -e instructions,L1-icache-load-misses -t 10

set -euo pipefail

DEFAULT_EVENTS="instructions,cycles,cache-misses,cache-references,L1-icache-load-misses,L1-dcache-load-misses"
DEFAULT_SECS=5

usage() {
    sed -n '2,/^set -/p' "$0" | grep '^#' | sed 's/^# \?//'
    exit "${1:-0}"
}

FILTER_A=""
FILTER_B=""
EVENTS="$DEFAULT_EVENTS"
SECS="$DEFAULT_SECS"
FORCE_SUITE=""

while [[ $# -gt 0 ]]; do
    case "$1" in
        -e) EVENTS="$2";      shift 2 ;;
        -t) SECS="$2";        shift 2 ;;
        -s) FORCE_SUITE="$2"; shift 2 ;;
        -h|--help) usage 0 ;;
        -*)  echo "Unknown option: $1" >&2; usage 1 ;;
        *)
            if   [[ -z "$FILTER_A" ]]; then FILTER_A="$1"
            elif [[ -z "$FILTER_B" ]]; then FILTER_B="$1"
            else echo "Unexpected argument: $1" >&2; usage 1
            fi
            shift ;;
    esac
done

if [[ -z "$FILTER_A" || -z "$FILTER_B" ]]; then
    echo "Error: two filters required." >&2
    usage 1
fi

# ── perf_event_paranoid ───────────────────────────────────────────────────────

PARANOID=$(cat /proc/sys/kernel/perf_event_paranoid 2>/dev/null || echo "99")
ORIGINAL_PARANOID="$PARANOID"

if (( PARANOID > 0 )); then
    echo "perf_event_paranoid=$PARANOID — trying sudo to lower to -1..."
    if sudo sh -c 'echo -1 > /proc/sys/kernel/perf_event_paranoid' 2>/dev/null; then
        echo "  ok — will restore $ORIGINAL_PARANOID on exit"
        trap 'sudo sh -c "echo $ORIGINAL_PARANOID > /proc/sys/kernel/perf_event_paranoid" 2>/dev/null || true' EXIT
    else
        echo "  sudo failed — perf may report 'Access denied'."
    fi
fi

# ── Resolve bench binary ──────────────────────────────────────────────────────

detect_suite() {
    case "$1" in
        baseline_*)                                       echo "baseline"   ;;
        writer_throughput_*|reader_throughput_*|\
        write_rate_impact_*|realistic_read_rates_*)       echo "concurrent" ;;
        payload_*)                                        echo "payload"    ;;
        *)                                                echo "concurrent" ;;
    esac
}

SUITE_A="${FORCE_SUITE:-$(detect_suite "$FILTER_A")}"
SUITE_B="${FORCE_SUITE:-$(detect_suite "$FILTER_B")}"

find_bin() {
    local suite="$1"
    cargo bench --bench "$suite" --no-run 2>&1 \
        | grep -oP 'target/release/deps/\K'"$suite"'-[a-f0-9]+(?=\))'
}

echo ""
echo "==> Building bench binaries..."
BIN_A=$(find_bin "$SUITE_A")
BIN_B=$(find_bin "$SUITE_B")

[[ -z "$BIN_A" ]] && { echo "Error: no binary for suite '$SUITE_A'" >&2; exit 1; }
[[ -z "$BIN_B" ]] && { echo "Error: no binary for suite '$SUITE_B'" >&2; exit 1; }

# ── Run both ──────────────────────────────────────────────────────────────────

DIVIDER="────────────────────────────────────────────────────────────────"

run_one() {
    local label="$1" bin="$2" filter="$3"
    echo ""
    echo "$DIVIDER"
    echo "  $label"
    echo "$DIVIDER"
    perf stat -e "$EVENTS" -- \
        "./target/release/deps/$bin" \
        --bench --profile-time "$SECS" \
        "$filter"
}

echo ""
echo "Events  : $EVENTS"
echo "Duration: ${SECS}s per group (--profile-time)"

run_one "A: $FILTER_A" "$BIN_A" "$FILTER_A"
run_one "B: $FILTER_B" "$BIN_B" "$FILTER_B"

echo ""
echo "$DIVIDER"
echo "  Done. Compare the perf stat blocks above."
echo "$DIVIDER"
