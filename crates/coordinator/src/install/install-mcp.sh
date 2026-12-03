#!/bin/sh
# Installs the hosting-gpu CLI and MCP server from the coordinator at
# __COORDINATOR_HTTP__ into ~/.local/bin, then registers it with Claude Code,
# Codex and Antigravity, so they can run work on this farm's GPUs.
#
#   curl -fsSL __COORDINATOR_HTTP__/install-mcp.sh | sh
main() {
  set -eu

  coordinator='__COORDINATOR_HTTP__'

  say() { printf '%s\n' "$*"; }
  fail() {
    printf 'error: %s\n' "$*" >&2
    exit 1
  }

  case $(uname -s) in
    Linux) vendor=unknown-linux-gnu ;;
    Darwin) vendor=apple-darwin ;;
    *) fail "unsupported OS $(uname -s). On Windows, run in PowerShell: irm $coordinator/install-mcp.ps1 | iex" ;;
  esac
  case $(uname -m) in
    x86_64 | amd64) arch=x86_64 ;;
    aarch64 | arm64) arch=aarch64 ;;
    *) fail "unsupported CPU $(uname -m)" ;;
  esac
  target=$arch-$vendor

  sha256=
  case $target in
__BUILDS__    *) ;;
  esac
  if [ -z "$sha256" ]; then
    fail "this coordinator has no hosting-gpu CLI build for $target.
  Ask the coordinator's owner to run: scripts/build-agent.sh --target $target
  Or build it from a hosting-gpu checkout: cargo install --path crates/cli"
  fi

  fetch() {
    if command -v curl >/dev/null 2>&1; then
      curl -fsSL "$1" -o "$2"
    elif command -v wget >/dev/null 2>&1; then
      wget -qO "$2" "$1"
    else
      fail "install curl or wget first"
    fi
  }

  bin_dir=$HOME/.local/bin
  bin=$bin_dir/hosting-gpu
  mkdir -p "$bin_dir"
  tmp=$(mktemp "$bin_dir/.hosting-gpu.XXXXXX")
  skill_tmp=$(mktemp "${TMPDIR:-/tmp}/hosting-gpu-skill.XXXXXX")
  trap 'rm -f "$tmp" "$skill_tmp"' EXIT

  url=$coordinator/download/cli/$target
  say "Downloading $url"
  fetch "$url" "$tmp"
  if command -v sha256sum >/dev/null 2>&1; then
    actual=$(sha256sum "$tmp" | cut -d' ' -f1)
  else
    actual=$(shasum -a 256 "$tmp" | cut -d' ' -f1)
  fi
  [ "$actual" = "$sha256" ] ||
    fail "checksum mismatch for $url (expected $sha256, got $actual). The build may have just changed; run the installer again."
  chmod 755 "$tmp"
  mv -f "$tmp" "$bin"
  say "Installed $bin"

  config_dir=$HOME/.config/hosting-gpu
  mkdir -p "$config_dir"
  printf '%s\n' "$coordinator" >"$config_dir/coordinator-url"
  say "Saved the coordinator address to $config_dir/coordinator-url"

  if command -v claude >/dev/null 2>&1; then
    claude mcp remove --scope user hosting-gpu >/dev/null 2>&1 || true
    claude mcp add hosting-gpu --scope user -- "$bin" mcp >/dev/null
    say "Registered the MCP server with Claude Code"
  fi
  if command -v codex >/dev/null 2>&1; then
    codex mcp remove hosting-gpu >/dev/null 2>&1 || true
    codex mcp add hosting-gpu -- "$bin" mcp >/dev/null
    say "Registered the MCP server with Codex"
  fi
  if [ -d "$HOME/.gemini" ] && command -v python3 >/dev/null 2>&1; then
    python3 - "$HOME/.gemini/config/mcp_config.json" "$bin" <<'PY'
import json, pathlib, sys
path, binary = pathlib.Path(sys.argv[1]), sys.argv[2]
path.parent.mkdir(parents=True, exist_ok=True)
text = path.read_text(encoding="utf-8").strip() if path.exists() else ""
config = json.loads(text) if text else {}
config.setdefault("mcpServers", {})["hosting-gpu"] = {"command": binary, "args": ["mcp"]}
path.write_text(json.dumps(config, indent=2) + "\n", encoding="utf-8")
PY
    say "Registered the MCP server with Antigravity"
  fi

  # The skill tells agents when to reach for the MCP tools.
  fetch "$coordinator/download/hosting-gpu-skill.md" "$skill_tmp"
  for home_dir in .agents .claude .codex .gemini/config; do
    [ "$home_dir" = .agents ] || [ -d "$HOME/$home_dir" ] || continue
    skill_dir=$HOME/$home_dir/skills/hosting-gpu
    # An older install linked this to a repo checkout; replace the link, not the checkout's file.
    [ -L "$skill_dir" ] && rm -f "$skill_dir"
    mkdir -p "$skill_dir"
    cp "$skill_tmp" "$skill_dir/SKILL.md"
    say "Installed the skill in $skill_dir"
  done

  case ":$PATH:" in
    *":$bin_dir:"*) ;;
    *) say "Add $bin_dir to your PATH to run hosting-gpu by name." ;;
  esac
  say ""
  say "Done. Check it with: $bin hosts"
  say "Then start a new Claude Code, Codex or Antigravity session and ask it which GPUs are free."
  say "For another agent, register this stdio MCP server: $bin mcp"
}

main "$@"
