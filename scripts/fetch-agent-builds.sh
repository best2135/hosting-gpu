#!/usr/bin/env bash
# Copies agent builds from GitHub into agent-dist/<target>/ for the coordinator
# to serve, using the gh CLI.
#
#   scripts/fetch-agent-builds.sh                  # the newest agent-v* release
#   scripts/fetch-agent-builds.sh --tag agent-v0.2.0
#   scripts/fetch-agent-builds.sh --run 1234567890 # artifacts of an "agent builds" run
#   scripts/fetch-agent-builds.sh --android        # the Android app from the newest green
#                                                  # "android" run on main; installed apps
#                                                  # older than it update before they open.
#                                                  # Safe to run from a timer: it skips a
#                                                  # build it already has.
#
# Builds already in agent-dist for other targets are kept. A running
# coordinator picks up the new files on its next request.
set -euo pipefail

script_dir=$(cd "$(dirname "$0")" && pwd)
script=$script_dir/${0##*/}
cd "$script_dir/.."
out=${AGENT_DIST:-agent-dist}

usage() { sed -n '2,15s/^# \{0,1\}//p' "$script"; }
fail() {
  echo "error: $*" >&2
  exit 1
}

tag='' run='' android=''
case ${1:-} in
  --tag) tag=${2:?--tag needs a value} ;;
  --run) run=${2:?--run needs a value} ;;
  --android) android=1 ;;
  -h | --help)
    usage
    exit 0
    ;;
  "") ;;
  *) fail "unknown argument $1 (see --help)" ;;
esac
command -v gh >/dev/null 2>&1 || fail "install the GitHub CLI (gh) and run gh auth login"

downloads=$(mktemp -d)
trap 'rm -rf "$downloads"' EXIT

# Installs one binary as agent-dist/<target>/<name>, replacing it atomically.
place() {
  local file=$1 target=$2 name=$3
  mkdir -p "$out/$target"
  cp "$file" "$out/$target/.$name.tmp"
  chmod 755 "$out/$target/.$name.tmp"
  mv -f "$out/$target/.$name.tmp" "$out/$target/$name"
  echo "$out/$target/$name"
}

if [ -n "$android" ]; then
  run=$(gh run list --workflow android.yml --branch main --status success --limit 1 \
    --json databaseId --jq '.[0].databaseId // empty')
  [ -n "$run" ] || fail "no successful android workflow run on main yet"
  if [ "$(cat "$out/android/hosting-gpu.run" 2>/dev/null)" = "$run" ]; then
    echo "Already have the Android app from run $run"
    exit 0
  fi
  echo "Fetching the Android app from run $run"
  gh run download "$run" --name hosting-gpu-debug --dir "$downloads" ||
    fail "run $run has no hosting-gpu-debug artifact (artifacts expire after 90 days; rerun the android workflow)"
  place "$downloads/app-debug.apk" android hosting-gpu.apk
  # The version goes last, so phones are never told to update before the APK is there.
  if [ -f "$downloads/version-code.txt" ]; then
    place "$downloads/version-code.txt" android hosting-gpu.version
  fi
  echo "$run" >"$out/android/hosting-gpu.run"
elif [ -n "$run" ]; then
  # One artifact per target, each holding the bare binary.
  gh run download "$run" --dir "$downloads"
  for dir in "$downloads"/*/; do
    target=$(basename "$dir")
    for file in "$dir"*; do place "$file" "$target" "$(basename "$file")"; done
  done
else
  if [ -z "$tag" ]; then
    tag=$(gh release list --limit 100 --json tagName --jq '[.[].tagName | select(startswith("agent-v"))][0] // empty')
    [ -n "$tag" ] || fail "no agent-v* release yet; push a tag like agent-v0.1.0, or pass --run"
  fi
  echo "Fetching release $tag"
  gh release download "$tag" --pattern 'hosting-gpu-agent-*' --dir "$downloads"
  # Assets are named hosting-gpu-agent-<target>[.exe].
  for file in "$downloads"/hosting-gpu-agent-*; do
    asset=$(basename "$file")
    target=${asset#hosting-gpu-agent-}
    case $target in
      *.exe) place "$file" "${target%.exe}" hosting-gpu-agent.exe ;;
      *) place "$file" "$target" hosting-gpu-agent ;;
    esac
  done
fi
