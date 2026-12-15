#!/usr/bin/env bash
set -euo pipefail
export KRAMECS_REGISTRY=1
exec bash "$(dirname "$0")/floci-http.sh"
