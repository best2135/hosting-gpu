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
  warn() { printf 'warning: %s\n' "$*" >&2; }
  # Prints arguments as a command line that a shell reads back as the same arguments.
  quote() {
    for arg; do
      case $arg in
        '' | *[!A-Za-z0-9_./:=@+-]*) printf "'%s' " "$(printf '%s' "$arg" | sed "s/'/'\\\\''/g")" ;;
        *) printf '%s ' "$arg" ;;
      esac
    done
  }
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

  # HOSTING_GPU_URL beats the saved address, so each registration pins it, and a value left
  # in the user's environment can't send the MCP server to another coordinator.
  pin=HOSTING_GPU_URL=$coordinator
  attempted=0
  registered=0
  # register AGENT RETRY_HINT COMMAND...: an empty hint suggests rerunning COMMAND.
  register() {
    agent=$1
    retry=$2
    shift 2
    [ -n "$retry" ] || retry="To retry, run: $(quote "$@")"
    attempted=$((attempted + 1))
    if output=$("$@" 2>&1); then
      registered=$((registered + 1))
      say "Registered the MCP server with $agent"
    else
      warn "couldn't register the MCP server with $agent:
$output
  $retry"
    fi
  }
  if command -v claude >/dev/null 2>&1; then
    claude mcp remove --scope user hosting-gpu >/dev/null 2>&1 || true
    register 'Claude Code' '' claude mcp add hosting-gpu --scope user -e "$pin" -- "$bin" mcp
  fi
  if command -v codex >/dev/null 2>&1; then
    codex mcp remove hosting-gpu >/dev/null 2>&1 || true
    register Codex '' codex mcp add hosting-gpu --env "$pin" -- "$bin" mcp
  fi
  if [ -d "$HOME/.gemini" ] && command -v python3 >/dev/null 2>&1; then
    register Antigravity "Fix $HOME/.gemini/config/mcp_config.json, then run this installer again." python3 -c '
import json, pathlib, sys
path, binary, url = pathlib.Path(sys.argv[1]), sys.argv[2], sys.argv[3]
path.parent.mkdir(parents=True, exist_ok=True)
text = path.read_text(encoding="utf-8").strip() if path.exists() else ""
config = json.loads(text) if text else {}
config.setdefault("mcpServers", {})["hosting-gpu"] = {
    "command": binary,
    "args": ["mcp"],
    "env": {"HOSTING_GPU_URL": url},
}
path.write_text(json.dumps(config, indent=2) + "\n", encoding="utf-8")
' "$HOME/.gemini/config/mcp_config.json" "$bin" "$coordinator"
  fi

  # The skill tells agents when to reach for the MCP tools.
  if fetch "$coordinator/download/hosting-gpu-skill.md" "$skill_tmp"; then
    for home_dir in .agents .claude .codex .gemini/config; do
      [ "$home_dir" = .agents ] || [ -d "$HOME/$home_dir" ] || continue
      skill_dir=$HOME/$home_dir/skills/hosting-gpu
      # An older install linked this to a repo checkout; replace the link, not the checkout's file.
      [ -L "$skill_dir" ] && rm -f "$skill_dir"
      if mkdir -p "$skill_dir" && cp "$skill_tmp" "$skill_dir/SKILL.md"; then
        say "Installed the skill in $skill_dir"
      else
        warn "couldn't install the skill in $skill_dir"
      fi
    done
  else
    warn "couldn't download the skill from $coordinator/download/hosting-gpu-skill.md"
  fi

  case ":$PATH:" in
    *":$bin_dir:"*) ;;
    *)
      say ""
      say "$bin_dir isn't on your PATH. To run hosting-gpu by name, run this and open a new terminal:"
      shell=${SHELL:-sh}
      case ${shell##*/} in
        fish) say "  fish_add_path $(quote "$bin_dir")" ;;
        zsh) say "  echo 'export PATH=\"\$HOME/.local/bin:\$PATH\"' >> ~/.zshrc" ;;
        bash) say "  echo 'export PATH=\"\$HOME/.local/bin:\$PATH\"' >> ~/.bashrc" ;;
        *) say "  echo 'export PATH=\"\$HOME/.local/bin:\$PATH\"' >> ~/.profile" ;;
      esac
      ;;
  esac
  if [ -n "${HOSTING_GPU_URL:-}" ] && [ "$HOSTING_GPU_URL" != "$coordinator" ]; then
    say ""
    warn "HOSTING_GPU_URL is set to $HOSTING_GPU_URL, which overrides the saved address when you run hosting-gpu yourself.
  Unset it, or set it to $coordinator. The MCP registrations above already use $coordinator."
  fi
  say ""
  say "Done. Check it with: $bin hosts"
  say "Then start a new Claude Code, Codex or Antigravity session and ask it which GPUs are free."
  say "For another agent, register this stdio MCP server: $bin mcp"
  if [ "$attempted" -gt 0 ] && [ "$registered" -eq 0 ]; then
    fail "couldn't register the MCP server with any agent; see the warnings above"
  fi
}

main "$@"
