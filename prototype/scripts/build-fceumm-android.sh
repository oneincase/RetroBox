#!/usr/bin/env bash
set -euo pipefail
exec bash "$(dirname "$0")/build-fceumm.sh" android "${1:?output directory}" "${2:?assets directory}/licenses"
