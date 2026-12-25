#!/usr/bin/env bash
set -euo pipefail

# 使用 cargo-sweep 自动清理超过指定天数（默认 2 天）未访问的 Cargo 编译产物。
# 可单独执行、由本地构建/测试脚本自动调用，或通过 --install-launchd 注册为 macOS 后台定时任务。

SCRIPT_DIR="$(cd "$(dirname "$0")" && pwd)"
WORKSPACE="$(cd "$SCRIPT_DIR/../.." && pwd)"
DAYS="${RETROBOX_SWEEP_DAYS:-2}"
DRY_RUN=0
ACTION="sweep"

while [[ $# -gt 0 ]]; do
  case "$1" in
    --install-launchd)
      ACTION="install-launchd"
      shift
      ;;
    --uninstall-launchd)
      ACTION="uninstall-launchd"
      shift
      ;;
    -d|--dry-run)
      DRY_RUN=1
      shift
      ;;
    -t|--days)
      DAYS="${2:?missing days argument}"
      shift 2
      ;;
    *)
      if [[ "$1" =~ ^[0-9]+$ ]]; then
        DAYS="$1"
        shift
      else
        echo "Usage: $0 [--days N] [--dry-run] [--install-launchd|--uninstall-launchd]" >&2
        exit 2
      fi
      ;;
  esac
done

PLIST_LABEL="com.retrobox.cargo-sweep"
PLIST_PATH="$HOME/Library/LaunchAgents/${PLIST_LABEL}.plist"
LOG_PATH="$HOME/Library/Logs/retrobox-cargo-sweep.log"

if [[ "$ACTION" == "uninstall-launchd" ]]; then
  if command -v launchctl >/dev/null 2>&1; then
    launchctl bootout "gui/$(id -u)/$PLIST_LABEL" >/dev/null 2>&1 || true
  fi
  rm -f "$PLIST_PATH"
  echo "Uninstalled $PLIST_LABEL"
  exit 0
fi

find_cargo_sweep() {
  if command -v cargo-sweep >/dev/null 2>&1; then
    command -v cargo-sweep
    return 0
  fi
  for candidate in \
    /opt/homebrew/bin/cargo-sweep \
    /usr/local/bin/cargo-sweep \
    "$HOME/.cargo/bin/cargo-sweep"
  do
    if [[ -x "$candidate" ]]; then
      echo "$candidate"
      return 0
    fi
  done
  return 1
}

if [[ "$ACTION" == "install-launchd" ]]; then
  if [[ "$(uname -s)" != "Darwin" ]]; then
    echo "LaunchAgent is only supported on macOS." >&2
    exit 1
  fi
  if ! SWEEP_BIN="$(find_cargo_sweep)"; then
    echo "cargo-sweep not found. Install via: brew install cargo-sweep" >&2
    exit 1
  fi
  # 直接调用 cargo-sweep 二进制（避免 launchd 经 /bin/bash 读取 ~/Documents 脚本被 macOS TCC 拦截）。
  mkdir -p "$(dirname "$PLIST_PATH")" "$(dirname "$LOG_PATH")"
  cat > "$PLIST_PATH" <<EOF
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>Label</key>
  <string>${PLIST_LABEL}</string>
  <key>ProgramArguments</key>
  <array>
    <string>${SWEEP_BIN}</string>
    <string>sweep</string>
    <string>--time</string>
    <string>${DAYS}</string>
    <string>${WORKSPACE}</string>
  </array>
  <key>WorkingDirectory</key>
  <string>${WORKSPACE}</string>
  <key>EnvironmentVariables</key>
  <dict>
    <key>PATH</key>
    <string>/opt/homebrew/bin:/usr/local/bin:/usr/bin:/bin:${HOME}/.cargo/bin</string>
  </dict>
  <key>RunAtLoad</key>
  <true/>
  <key>StartInterval</key>
  <integer>43200</integer>
  <key>StandardOutPath</key>
  <string>${LOG_PATH}</string>
  <key>StandardErrorPath</key>
  <string>${LOG_PATH}</string>
</dict>
</plist>
EOF
  launchctl bootout "gui/$(id -u)/$PLIST_LABEL" >/dev/null 2>&1 || true
  launchctl bootstrap "gui/$(id -u)" "$PLIST_PATH"
  echo "Installed & loaded $PLIST_PATH (every 12h + login, threshold=${DAYS}d)"
  exit 0
fi

if [[ "${RETROBOX_SKIP_SWEEP:-0}" == "1" ]]; then
  exit 0
fi

if ! SWEEP_BIN="$(find_cargo_sweep)"; then
  echo "[cargo-sweep] not installed; skipping cleanup (install with: brew install cargo-sweep or cargo install cargo-sweep)"
  exit 0
fi

SWEEP_ARGS=(sweep --time "$DAYS")
if [[ "$DRY_RUN" == "1" ]]; then
  SWEEP_ARGS+=(--dry-run)
fi

sweep_root() {
  local root="$1"
  if [[ -f "$root/Cargo.toml" && -d "$root/target" ]]; then
    (cd "$root" && PATH="$(dirname "$SWEEP_BIN"):$PATH" "$SWEEP_BIN" "${SWEEP_ARGS[@]}")
  fi
}

if command -v git >/dev/null 2>&1 && git -C "$WORKSPACE" rev-parse --is-inside-work-tree >/dev/null 2>&1; then
  while IFS= read -r line; do
    if [[ "$line" == worktree\ * ]]; then
      wt="${line#worktree }"
      sweep_root "$wt"
    fi
  done < <(git -C "$WORKSPACE" worktree list --porcelain)
else
  sweep_root "$WORKSPACE"
fi
