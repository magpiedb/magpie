#!/usr/bin/env bash
# See bench/FAIR-RUN.md. dry, estimate, report and stage run without AWS credentials.
set -euo pipefail
set +x
umask 077
cd "$(dirname "$0")/../.."
case "${1:-}" in
  dry) exec python3 -B bench/ec2/test-release.py ;;
  *) exec python3 -B bench/ec2/release.py "$@" ;;
esac
