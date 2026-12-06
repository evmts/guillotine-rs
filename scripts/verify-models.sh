#!/usr/bin/env bash
set -euo pipefail
python3 scripts/check-memory-audit.py
python3 verify/smt/run_smt_suite.py --check
python3 verify/smt/run_smt_suite.py
scratch=$(mktemp -d)
trap 'rm -rf "$scratch"' EXIT
cp -R verify src "$scratch/"
echo '// mutation' >> "$scratch/src/native_keccak.rs"
if python3 "$scratch/verify/smt/run_smt_suite.py" --check; then
    echo "undetected mutation" >&2
    exit 1
fi
if grep -nwE 'sorry|admit|axiom' formal/*.lean formal/GuillotineRsFormal/*.lean; then
    exit 1
fi
grep -hc '^theorem ' formal/*.lean formal/GuillotineRsFormal/*.lean | awk '{n+=$1} END {print n, "theorems"}'
