# Source from a benchmark script running its servers as foreground programs
# in background jobs. Only stop children listed by this shell's job table.
stop_benchmark_jobs() {
  local pid
  local -a children=()
  for pid in $(jobs -pr); do
    if [[ -z ${1:-} || $pid == "$1" ]]; then
      children+=("$pid")
      kill -TERM "$pid" 2>/dev/null || true
    fi
  done
  for pid in "${children[@]}"; do
    wait "$pid" 2>/dev/null || true
  done
}
trap stop_benchmark_jobs EXIT
