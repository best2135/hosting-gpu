#!/usr/bin/env bash
# Builds the hosting-gpu agent and CLI and copies them to agent-dist/<target>/,
# where the coordinator serves them to /install.sh, /install.ps1,
# /install-mcp.sh and /install-mcp.ps1.
#
#   scripts/build-agent.sh                                  # this machine's target
#   scripts/build-agent.sh --target x86_64-pc-windows-gnu   # repeatable
#
# Targets other than this machine's, and every Linux target, build with
# cargo-zigbuild when it is installed (`cargo install cargo-zigbuild`, plus zig).
# Linux builds then link against glibc 2.28, so they run on distros older than
# the one building them. macOS targets need the macOS SDK (SDKROOT) to link, so
# build those on a Mac or take them from CI (scripts/fetch-agent-builds.sh).
set -euo pipefail

script_dir=$(cd "$(dirname "$0")" && pwd)
script=$script_dir/${0##*/}
cd "$script_dir/.."
out=${AGENT_DIST:-agent-dist}
target_dir=${CARGO_TARGET_DIR:-target}
glibc=2.28

usage() { sed -n '2,13s/^# \{0,1\}//p' "$script"; }
fail() {
  echo "error: $*" >&2
  exit 1
}

targets=()
while [ $# -gt 0 ]; do
  case $1 in
    --target)
      [ $# -ge 2 ] || fail "--target needs a value"
      targets+=("$2")
      shift 2
      ;;
    --target=*)
      targets+=("${1#--target=}")
      shift
      ;;
    -h | --help)
      usage
      exit 0
      ;;
    *) fail "unknown argument $1 (see --help)" ;;
  esac
done

host=$(rustc -vV | sed -n 's/^host: //p')
[ ${#targets[@]} -gt 0 ] || targets=("$host")
have_zigbuild=$(cargo zigbuild --help >/dev/null 2>&1 && echo 1 || true)

for target in "${targets[@]}"; do
  case $target in
    *-linux-gnu) zig_target=$target.$glibc ;;
    *) zig_target=$target ;;
  esac
  if [ -n "$have_zigbuild" ] && { [ "$target" != "$host" ] || [ "$zig_target" != "$target" ]; }; then
    if command -v rustup >/dev/null 2>&1; then rustup target add "$target" >/dev/null; fi
    cargo zigbuild --release -p hosting-gpu-agent -p hosting-gpu-cli --target "$zig_target"
    built=$target_dir/$target/release
  elif [ "$target" = "$host" ]; then
    case $target in
      *-linux-gnu) echo "warning: cargo-zigbuild is not installed, so this build needs glibc $(ldd --version | sed -n '1s/.* //p') or newer" >&2 ;;
    esac
    cargo build --release -p hosting-gpu-agent -p hosting-gpu-cli
    built=$target_dir/release
  else
    fail "building for $target needs cargo-zigbuild: cargo install cargo-zigbuild (and install zig)"
  fi

  suffix=
  case $target in *-windows-*) suffix=.exe ;; esac
  mkdir -p "$out/$target"
  for name in hosting-gpu-agent hosting-gpu; do
    exe=$name$suffix
    # Copy then rename, so a coordinator never serves a half-written file.
    cp "$built/$exe" "$out/$target/.$exe.tmp"
    chmod 755 "$out/$target/.$exe.tmp"
    mv -f "$out/$target/.$exe.tmp" "$out/$target/$exe"
    echo "$out/$target/$exe"
  done
done
