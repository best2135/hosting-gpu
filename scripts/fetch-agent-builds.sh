#!/usr/bin/env bash
# Copies agent and CLI builds from GitHub into agent-dist/<target>/ for the
# coordinator to serve, using the gh CLI.
#
#   scripts/fetch-agent-builds.sh                  # the newest agent-v* release
#   scripts/fetch-agent-builds.sh --tag agent-v0.2.0
#   scripts/fetch-agent-builds.sh --run 1234567890 # artifacts of an "agent builds" run
#   scripts/fetch-agent-builds.sh --android        # the Android app from the newest green
#                                                  # "android" run on main; installed apps
#                                                  # older than it update before they open.
#   scripts/fetch-agent-builds.sh --main           # the newest green "agent builds" run on
#                                                  # main, then --android. Agents and CLIs
#                                                  # update themselves to what it copies.
#
# --android and --main are safe to run from a timer: they skip a build they
# already have. Builds already in agent-dist for other targets are kept. A
# running coordinator picks up the new files within seconds.
set -euo pipefail

script_dir=$(cd "$(dirname "$0")" && pwd)
script=$script_dir/${0##*/}
cd "$script_dir/.."
out=${AGENT_DIST:-agent-dist}

usage() { sed -n '2,18s/^# \{0,1\}//p' "$script"; }
fail() {
  echo "error: $*" >&2
  exit 1
}

tag='' run='' android='' main=''
case ${1:-} in
  --tag) tag=${2:?--tag needs a value} ;;
  --run) run=${2:?--run needs a value} ;;
  --android) android=1 ;;
  --main) main=1 android=1 ;;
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

# The newest successful run of a workflow on main, or nothing.
newest_green() {
  gh run list --workflow "$1" --branch main --status success --limit 1 \
    --json databaseId --jq '.[0].databaseId // empty'
}

# One artifact per target, each holding the bare binaries.
fetch_run() {
  local run=$1 dir target file
  mkdir -p "$downloads/run-$run"
  gh run download "$run" --dir "$downloads/run-$run"
  for dir in "$downloads/run-$run"/*/; do
    target=$(basename "$dir")
    for file in "$dir"*; do place "$file" "$target" "$(basename "$file")"; done
  done
}

fetch_android() {
  local run
  run=$(newest_green android.yml)
  [ -n "$run" ] || fail "no successful android workflow run on main yet"
  if [ "$(cat "$out/android/hosting-gpu.run" 2>/dev/null)" = "$run" ]; then
    echo "Already have the Android app from run $run"
    return
  fi
  echo "Fetching the Android app from run $run"
  gh run download "$run" --name hosting-gpu-debug --dir "$downloads/android" ||
    fail "run $run has no hosting-gpu-debug artifact (artifacts expire after 90 days; rerun the android workflow)"
  place "$downloads/android/app-debug.apk" android hosting-gpu.apk
  # The version goes last, so phones are never told to update before the APK is there.
  if [ -f "$downloads/android/version-code.txt" ]; then
    place "$downloads/android/version-code.txt" android hosting-gpu.version
  fi
  echo "$run" >"$out/android/hosting-gpu.run"
}

if [ -n "$main" ]; then
  run=$(newest_green agent-builds.yml)
  if [ -z "$run" ]; then
    echo "No successful agent builds run on main yet"
  elif [ "$(cat "$out/agent-builds.run" 2>/dev/null)" = "$run" ]; then
    echo "Already have the agent and CLI builds from run $run"
  else
    echo "Fetching the agent and CLI builds from run $run"
    fetch_run "$run"
    echo "$run" >"$out/agent-builds.run"
  fi
fi
if [ -n "$android" ]; then
  fetch_android
elif [ -n "$run" ]; then
  fetch_run "$run"
else
  if [ -z "$tag" ]; then
    tag=$(gh release list --limit 100 --json tagName --jq '[.[].tagName | select(startswith("agent-v"))][0] // empty')
    [ -n "$tag" ] || fail "no agent-v* release yet; push a tag like agent-v0.1.0, or pass --run"
  fi
  echo "Fetching release $tag"
  gh release download "$tag" --pattern 'hosting-gpu-*' --dir "$downloads"
  # Assets are named hosting-gpu-agent-<target>[.exe] and hosting-gpu-<target>[.exe].
  for file in "$downloads"/hosting-gpu-*; do
    asset=$(basename "$file")
    case $asset in
      hosting-gpu-agent-*) name=hosting-gpu-agent target=${asset#hosting-gpu-agent-} ;;
      *) name=hosting-gpu target=${asset#hosting-gpu-} ;;
    esac
    case $target in
      *.exe) place "$file" "${target%.exe}" "$name.exe" ;;
      *) place "$file" "$target" "$name" ;;
    esac
  done
fi
