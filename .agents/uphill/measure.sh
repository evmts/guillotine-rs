set -eu
measure() {
    metric=$1
    shift
    if "$@"; then result=pass; else result=fail; fi
    echo "$metric . $result" >> "$UPHILL_METRICS"
}
measure audit python3 scripts/check-memory-audit.py
measure pins python3 verify/smt/run_smt_suite.py --check
