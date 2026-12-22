#!/usr/bin/env bash
set -euo pipefail

DO_BUILD=false
RUNS=5
IDLE_SECS=10

usage() {
    cat <<EOF
Usage: $0 [--build] [--runs N] [--idle-secs S] [-h|--help]

Options:
  --build          Build release lumen-ui binary before measuring (auto-builds if missing)
  --runs N         Number of frame-1 startup benchmark runs (default: 5)
  --idle-secs S    Idle measurement window in seconds (default: 10)
  -h, --help       Show this help message and exit
EOF
}

while [[ $# -gt 0 ]]; do
    case "$1" in
        --build)
            DO_BUILD=true
            shift
            ;;
        --runs)
            if [[ $# -lt 2 || ! "$2" =~ ^[1-9][0-9]*$ ]]; then
                echo "Error: --runs requires a positive integer" >&2
                exit 1
            fi
            RUNS="$2"
            shift 2
            ;;
        --runs=*)
            val="${1#--runs=}"
            if [[ ! "$val" =~ ^[1-9][0-9]*$ ]]; then
                echo "Error: --runs requires a positive integer" >&2
                exit 1
            fi
            RUNS="$val"
            shift
            ;;
        --idle-secs)
            if [[ $# -lt 2 || ! "$2" =~ ^[1-9][0-9]*$ ]]; then
                echo "Error: --idle-secs requires a positive integer" >&2
                exit 1
            fi
            IDLE_SECS="$2"
            shift 2
            ;;
        --idle-secs=*)
            val="${1#--idle-secs=}"
            if [[ ! "$val" =~ ^[1-9][0-9]*$ ]]; then
                echo "Error: --idle-secs requires a positive integer" >&2
                exit 1
            fi
            IDLE_SECS="$val"
            shift
            ;;
        -h|--help)
            usage
            exit 0
            ;;
        *)
            echo "Unknown option: $1" >&2
            usage >&2
            exit 1
            ;;
    esac
done

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT_DIR"

BIN_PATH="$ROOT_DIR/target/release/lumen-ui"
TMP_DIR="$(mktemp -d "${TMPDIR:-/tmp}/lumen-bench-runtime.XXXXXX")"
ACTIVE_PID=""

cleanup() {
    if [[ -n "$ACTIVE_PID" ]] && kill -0 "$ACTIVE_PID" 2>/dev/null; then
        kill -TERM "$ACTIVE_PID" 2>/dev/null || true
        wait "$ACTIVE_PID" 2>/dev/null || true
    fi
    rm -rf "$TMP_DIR"
}
trap cleanup EXIT INT TERM

print_binary_size() {
    local bytes mib
    bytes="$(stat -c '%s' "$BIN_PATH")"
    mib="$(awk -v b="$bytes" 'BEGIN { printf "%.2f", b / (1024.0 * 1024.0) }')"
    echo "$bytes|$mib"
}

if [[ "$DO_BUILD" == true ]]; then
    echo "==> Building lumen-ui (release)..." >&2
    cargo build --release -p lumen-ui
fi

if [[ -z "${DISPLAY:-}" && -z "${WAYLAND_DISPLAY:-}" ]]; then
    echo "==> Headless environment detected (DISPLAY and WAYLAND_DISPLAY are unset); skipping GUI runtime benchmarks."
    if [[ -f "$BIN_PATH" ]]; then
        IFS='|' read -r BIN_BYTES BIN_MIB <<< "$(print_binary_size)"
        echo ""
        echo "| Metric | Value |"
        echo "| --- | --- |"
        echo "| Release binary size (\`target/release/lumen-ui\`) | ${BIN_MIB} MiB (${BIN_BYTES} bytes) |"
        echo "| GUI runtime benchmarks | Skipped (headless environment) |"
    fi
    exit 0
fi

if [[ ! -f "$BIN_PATH" ]]; then
    echo "==> Release binary missing; building lumen-ui (release)..." >&2
    cargo build --release -p lumen-ui
fi

IFS='|' read -r BIN_BYTES BIN_MIB <<< "$(print_binary_size)"
CLK_TCK="$(getconf CLK_TCK 2>/dev/null || echo 100)"

# Parse /proc/<pid>/status for VmRSS and VmHWM (reported by Linux kernel in kB / KiB).
read_proc_mem_kib() {
    local pid="$1"
    awk '
        /^VmRSS:/ { rss = $2 }
        /^VmHWM:/ { hwm = $2 }
        END { printf "%d %d\n", rss + 0, hwm + 0 }
    ' "/proc/$pid/status"
}

# Parse /proc/<pid>/stat safely AFTER the last ")" of comm so process names with
# spaces, hyphens, or parentheses never shift field indices.
# After stripping up to the final ") ", field 1 is state (stat field 3),
# field 12 is utime (stat field 14), and field 13 is stime (stat field 15).
read_proc_cpu_ticks() {
    local pid="$1"
    awk '{
        sub(/^.*\) /, "")
        printf "%.0f\n", ($12 + $13)
    }' "/proc/$pid/stat"
}

# 1. Cold/warm frame-1 startup latency across N runs
echo "==> Measuring frame-1 startup latency ($RUNS runs)..." >&2
STARTUP_SAMPLES_FILE="$TMP_DIR/startup_samples.txt"
: > "$STARTUP_SAMPLES_FILE"

for ((i = 1; i <= RUNS; i++)); do
    LOG_FILE="$TMP_DIR/startup_run_${i}.log"
    "$BIN_PATH" --bench-exit-after-frame --no-session --bench-log "$LOG_FILE" >/dev/null
    val="$(sed -n 's/^startup_ms=//p' "$LOG_FILE" | head -n1)"
    if [[ -z "$val" ]]; then
        echo "Error: failed to read startup_ms from $LOG_FILE (run $i)" >&2
        exit 1
    fi
    echo "$val" >> "$STARTUP_SAMPLES_FILE"
done

read -r STARTUP_MIN STARTUP_MEDIAN STARTUP_MAX <<< "$(
    sort -n "$STARTUP_SAMPLES_FILE" | awk '
        { a[NR] = $1 }
        END {
            min = a[1]
            max = a[NR]
            if (NR % 2 == 1) {
                med = a[(NR + 1) / 2]
            } else {
                med = (a[NR / 2] + a[NR / 2 + 1]) / 2.0
            }
            printf "%.2f %.2f %.2f\n", min, med, max
        }
    '
)"

measure_idle_scenario() {
    local label="$1"
    shift
    echo "==> Measuring ${IDLE_SECS}s idle RSS & CPU ($label)..." >&2

    "$BIN_PATH" --no-session "$@" >/dev/null 2>&1 &
    ACTIVE_PID=$!

    # Allow 1.5s for window creation, GPU pipeline init, and first frame presentation.
    sleep 1.5
    if ! kill -0 "$ACTIVE_PID" 2>/dev/null; then
        echo "Error: lumen-ui exited prematurely during '$label' settle phase" >&2
        exit 1
    fi

    local rss0_kib hwm0_kib ticks0 rss1_kib hwm1_kib ticks1
    read -r rss0_kib hwm0_kib <<< "$(read_proc_mem_kib "$ACTIVE_PID")"
    ticks0="$(read_proc_cpu_ticks "$ACTIVE_PID")"

    sleep "$IDLE_SECS"
    if ! kill -0 "$ACTIVE_PID" 2>/dev/null; then
        echo "Error: lumen-ui exited prematurely during '$label' idle window" >&2
        exit 1
    fi

    read -r rss1_kib hwm1_kib <<< "$(read_proc_mem_kib "$ACTIVE_PID")"
    ticks1="$(read_proc_cpu_ticks "$ACTIVE_PID")"

    kill -TERM "$ACTIVE_PID" 2>/dev/null || true
    wait "$ACTIVE_PID" 2>/dev/null || true
    ACTIVE_PID=""

    awk -v rss="$rss1_kib" -v hwm="$hwm1_kib" \
        -v t0="$ticks0" -v t1="$ticks1" \
        -v hz="$CLK_TCK" -v secs="$IDLE_SECS" '
        BEGIN {
            rss_mib = rss / 1024.0
            hwm_mib = hwm / 1024.0
            dt = (t1 >= t0) ? (t1 - t0) : 0
            cpu_ms = (dt * 1000.0) / hz
            cpu_pct = (cpu_ms / (secs * 1000.0)) * 100.0
            printf "%.2f|%.2f|%.2f|%.3f\n", rss_mib, hwm_mib, cpu_ms, cpu_pct
        }
    '
}

# 2. Empty buffer idle memory & CPU
IFS='|' read -r EMPTY_RSS_MIB EMPTY_HWM_MIB EMPTY_CPU_MS EMPTY_CPU_PCT <<< "$(
    measure_idle_scenario "empty buffer"
)"

# 3. 50,000-line synthetic Rust file idle memory & CPU
TMP_50K_RS="$TMP_DIR/synthetic_50k.rs"
awk '
    BEGIN {
        print "// Synthetic 50,000-line Rust file for Lumen runtime benchmark"
        for (i = 2; i <= 50000; i++) {
            printf "pub fn bench_fn_%05d(seed: u64) -> u64 { seed.wrapping_mul(31).wrapping_add(%d) }\n", i, i
        }
    }
' > "$TMP_50K_RS"

IFS='|' read -r LARGE_RSS_MIB LARGE_HWM_MIB LARGE_CPU_MS LARGE_CPU_PCT <<< "$(
    measure_idle_scenario "50,000-line Rust buffer" "$TMP_50K_RS"
)"

echo ""
echo "### Lumen Runtime Benchmarks (Linux)"
echo ""
echo "| Metric | Result |"
echo "| --- | --- |"
echo "| Release binary size (\`target/release/lumen-ui\`) | ${BIN_MIB} MiB (${BIN_BYTES} bytes) |"
echo "| Frame-1 \`startup_ms\` (${RUNS} runs: min / median / max) | ${STARTUP_MIN} ms / ${STARTUP_MEDIAN} ms / ${STARTUP_MAX} ms |"
echo "| Empty buffer \`VmRSS\` / \`VmHWM\` (after ${IDLE_SECS}s idle) | ${EMPTY_RSS_MIB} MiB / ${EMPTY_HWM_MIB} MiB |"
echo "| Empty buffer ${IDLE_SECS}s idle CPU delta | ${EMPTY_CPU_MS} ms (${EMPTY_CPU_PCT}%) |"
echo "| 50k-line \`.rs\` \`VmRSS\` / \`VmHWM\` (after ${IDLE_SECS}s idle) | ${LARGE_RSS_MIB} MiB / ${LARGE_HWM_MIB} MiB |"
echo "| 50k-line \`.rs\` ${IDLE_SECS}s idle CPU delta | ${LARGE_CPU_MS} ms (${LARGE_CPU_PCT}%) |"
