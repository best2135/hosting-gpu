#!/usr/bin/env bash
set -euo pipefail

COORDINATOR_URL=""
while [[ $# -gt 0 ]]; do
  case "$1" in
    --coordinator)
      COORDINATOR_URL="${2:-}"
      if [[ -z "$COORDINATOR_URL" ]]; then
        echo "Error: --coordinator requires a URL" >&2
        exit 1
      fi
      shift 2
      ;;
    -h|--help)
      cat <<'EOF'
Usage: scripts/install-agent-tools.sh [--coordinator <URL>]

Builds and installs:
  1. ~/.local/bin/hosting-gpu (CLI + stdio MCP server)
  2. Global skill symlinks for ~/.agents, ~/.claude, ~/.codex, and ~/.gemini/config
  3. Global stdio MCP registration for Claude Code, Codex, and Antigravity (AGY)

Options:
  --coordinator <URL>  Save default coordinator URL to ~/.config/hosting-gpu/coordinator-url
EOF
      exit 0
      ;;
    *)
      echo "Unknown option: $1" >&2
      exit 1
      ;;
  esac
done

REPO_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
BIN_PATH="$HOME/.local/bin/hosting-gpu"
SKILL_SRC="$REPO_ROOT/skills/hosting-gpu"

if [[ -n "$COORDINATOR_URL" ]]; then
  mkdir -p "$HOME/.config/hosting-gpu"
  printf '%s\n' "${COORDINATOR_URL%/}" > "$HOME/.config/hosting-gpu/coordinator-url"
  echo "Saved default coordinator URL to $HOME/.config/hosting-gpu/coordinator-url"
fi

echo "Building hosting-gpu CLI & MCP server (release)..."
cargo build --release --manifest-path "$REPO_ROOT/Cargo.toml" -p hosting-gpu-cli
install -Dm755 "$REPO_ROOT/target/release/hosting-gpu" "$BIN_PATH"
echo "Installed $BIN_PATH"

for skills_dir in \
  "$HOME/.agents/skills" \
  "$HOME/.claude/skills" \
  "$HOME/.codex/skills" \
  "$HOME/.gemini/config/skills"
do
  mkdir -p "$skills_dir"
  ln -sfn "$SKILL_SRC" "$skills_dir/hosting-gpu"
  echo "Linked skill -> $skills_dir/hosting-gpu"
done

if command -v claude >/dev/null 2>&1; then
  claude mcp remove --scope user hosting-gpu >/dev/null 2>&1 || true
  claude mcp add --scope user hosting-gpu -- "$BIN_PATH" mcp
  echo "Registered hosting-gpu MCP server in Claude Code (user scope)"
else
  echo "Skipped Claude Code MCP registration ('claude' not found on PATH)"
fi

if command -v codex >/dev/null 2>&1; then
  codex mcp remove hosting-gpu >/dev/null 2>&1 || true
  codex mcp add hosting-gpu -- "$BIN_PATH" mcp
  echo "Registered hosting-gpu MCP server in Codex"
else
  echo "Skipped Codex MCP registration ('codex' not found on PATH)"
fi

mkdir -p "$HOME/.gemini/config"
python3 - "$HOME/.gemini/config/mcp_config.json" "$BIN_PATH" <<'PY'
import json
import pathlib
import sys

cfg_path = pathlib.Path(sys.argv[1])
bin_path = sys.argv[2]

data = {}
if cfg_path.exists():
    raw = cfg_path.read_text(encoding="utf-8").strip()
    if raw:
        data = json.loads(raw)

servers = data.setdefault("mcpServers", {})
servers["hosting-gpu"] = {
    "command": bin_path,
    "args": ["mcp"],
}
cfg_path.write_text(json.dumps(data, indent=2) + "\n", encoding="utf-8")
PY
echo "Registered hosting-gpu MCP server in Antigravity ($HOME/.gemini/config/mcp_config.json)"

echo
echo "Done. New Claude Code, Codex, and Antigravity sessions will now discover hosting-gpu automatically."
