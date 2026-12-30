#!/usr/bin/env bash
# Extract the Jammy C++ runtime without changing the host's installed toolchain.
set -euo pipefail
_root="$(cd "$(dirname "$0")/../.." && pwd)"
if [[ "${RETROBOX_FORCE_LOCAL_CORES:-0}" != "1" ]]; then
  _core_repo="${RETROBOX_CORE_DIR:-$(cd "$_root/.." && pwd)/RetroBoxCore}"
  if [[ -f "$_core_repo/scripts/stage-linux-runtime.sh" ]]; then
    exec bash "$_core_repo/scripts/stage-linux-runtime.sh" "$@"
  fi
fi
dst="$_root/platforms/linux-x86_64"
tmp="$(mktemp -d)"
trap 'rm -rf "$tmp"' EXIT
cd "$tmp"
apt-get -o Acquire::Retries=3 download libstdc++6
deb=(libstdc++6_*.deb)
base="$(dpkg-deb -f "${deb[0]}" Depends | grep -oE 'gcc-[0-9]+-base' | head -1)"
version="$(dpkg-deb -f "${deb[0]}" Version)"
apt-get -o Acquire::Retries=3 download "$base=$version"
for package in *.deb; do dpkg-deb -x "$package" unpacked; done
runtime=unpacked/usr/lib/x86_64-linux-gnu/libstdc++.so.6
readelf -V "$runtime" > versions
grep -qw 'GLIBCXX_3.4.31' versions || { echo "Jammy GCC 13+ runtime required" >&2; exit 1; }
glibc="$(grep -oE 'GLIBC_[0-9.]*' versions | sort -Vu | tail -1)"
dpkg --compare-versions "${glibc#GLIBC_}" le 2.35
mkdir -p "$dst/runtime" "$dst/licenses"
install -m 644 "$runtime" "$dst/runtime/libstdc++.so.6"
install -m 644 "unpacked/usr/share/doc/$base/copyright" "$dst/licenses/libstdc++-copyright"
printf '%s %s\n' "$base" "$version" > "$dst/licenses/libstdc++-version"
echo "Staged libstdc++ $version ($glibc)"
