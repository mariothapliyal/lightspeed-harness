#!/usr/bin/env bash
# Runs what CI runs on Linux, in the same order, and stops at the first failure.
#
#   bash scripts/check.sh                 everything the rust and docs workflows run
#   bash scripts/check.sh --fast CRATE    format, clippy and tests of one crate only
#   bash scripts/check.sh --python        also build lsh and run the Python suite
#
# The Mac app has its own scripts (scripts/build_mac_app.sh, then
# scripts/test_mac_app.sh) and needs a Mac. The pinned outside engines
# (SolidCraft, FieldCraft, Specify PMI) run in their own CI jobs.
set -euo pipefail

cd "$(dirname "$0")/.."

fast_crate=""
python=0
while [ $# -gt 0 ]; do
  case "$1" in
    --fast)
      [ $# -ge 2 ] || { echo "--fast needs a crate name, such as harness-cam" >&2; exit 2; }
      fast_crate="$2"
      shift 2
      ;;
    --python)
      python=1
      shift
      ;;
    -h | --help)
      sed -n '2,10p' "$0"
      exit 0
      ;;
    *)
      echo "unknown option: $1 (see --help)" >&2
      exit 2
      ;;
  esac
done

step() {
  printf '\n== %s\n' "$*"
  "$@"
}

if [ -n "$fast_crate" ]; then
  step cargo fmt --package "$fast_crate" --check
  step cargo clippy --package "$fast_crate" --all-targets --locked -- -D warnings
  step cargo test --package "$fast_crate" --locked
  printf '\nOnly %s was checked. Run bash scripts/check.sh before you push.\n' "$fast_crate"
  exit 0
fi

# The rust workflow.
step cargo fmt --all --check
step cargo clippy --workspace --all-targets --locked -- -D warnings
step cargo test --workspace --locked

# The docs workflow.
step python3 scripts/check_docs.py
step python3 scripts/status.py --check
step python3 scripts/check_clients.py
step python3 -m unittest discover -s scripts -p "test_*.py"

# The python workflow, on this machine's Python.
if [ "$python" = 1 ]; then
  step cargo build -p harness-cli --locked
  (cd python && step python3 -m unittest discover -t . -s tests)
fi

printf '\nAll checks passed.\n'
