#!/usr/bin/env bash
set -euo pipefail
_script_dir="$(cd "$(dirname "$0")" && pwd)"
_root="$(cd "$_script_dir/../.." && pwd)"
if [[ "${RETROBOX_FORCE_LOCAL_CORES:-0}" != "1" ]]; then
  _core_repo="${RETROBOX_CORE_DIR:-$(cd "$_root/.." && pwd)/RetroBoxCore}"
  if [[ -f "$_core_repo/scripts/build-fceumm-android.sh" ]]; then
    exec bash "$_core_repo/scripts/build-fceumm-android.sh" "$@"
  fi
fi
exec bash "$_script_dir/build-fceumm.sh" android "${1:?output directory}" "${2:?assets directory}/licenses"
