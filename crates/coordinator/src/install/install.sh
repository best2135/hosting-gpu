#!/bin/sh
# Installs the hosting-gpu agent from the coordinator at __COORDINATOR_HTTP__
# into ~/.local/bin and starts it as a user service (systemd on Linux, launchd
# on macOS), so this machine shares its GPU whenever it is on.
#
#   curl -fsSL __COORDINATOR_HTTP__/install.sh | sh
#   curl -fsSL __COORDINATOR_HTTP__/install.sh | sh -s -- --no-service
#   curl -fsSL __COORDINATOR_HTTP__/install.sh | sh -s -- --no-auto-update
#
# The agent then updates itself whenever the coordinator serves a new build,
# unless --no-auto-update was given.
main() {
  set -eu

  coordinator='__COORDINATOR_HTTP__'
  agent_socket='__AGENT_SOCKET__'
  service=1
  update_flag=

  for arg in "$@"; do
    case $arg in
      --no-service) service=0 ;;
      --no-auto-update) update_flag=' --no-auto-update' ;;
      *)
        echo "unknown option: $arg (options are --no-service and --no-auto-update)" >&2
        exit 2
        ;;
    esac
  done

  say() { printf '%s\n' "$*"; }
  fail() {
    printf 'error: %s\n' "$*" >&2
    exit 1
  }

  case $(uname -s) in
    Linux) os=linux vendor=unknown-linux-gnu ;;
    Darwin) os=macos vendor=apple-darwin ;;
    *) fail "unsupported OS $(uname -s). On Windows, run in PowerShell: irm $coordinator/install.ps1 | iex" ;;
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
    fail "this coordinator has no agent build for $target.
  Ask the coordinator's owner to run: scripts/build-agent.sh --target $target
  Or build it from a hosting-gpu checkout: cargo install --path crates/agent"
  fi

  bin_dir=$HOME/.local/bin
  bin=$bin_dir/hosting-gpu-agent
  mkdir -p "$bin_dir"
  tmp=$(mktemp "$bin_dir/.hosting-gpu-agent.XXXXXX")
  trap 'rm -f "$tmp"' EXIT

  url=$coordinator/download/agent/$target
  say "Downloading $url"
  if command -v curl >/dev/null 2>&1; then
    curl -fsSL "$url" -o "$tmp"
  elif command -v wget >/dev/null 2>&1; then
    wget -qO "$tmp" "$url"
  else
    fail "install curl or wget first"
  fi

  if command -v sha256sum >/dev/null 2>&1; then
    actual=$(sha256sum "$tmp" | cut -d' ' -f1)
  else
    actual=$(shasum -a 256 "$tmp" | cut -d' ' -f1)
  fi
  [ "$actual" = "$sha256" ] ||
    fail "checksum mismatch for $url (expected $sha256, got $actual). The build may have just changed; run the installer again."

  chmod 755 "$tmp"
  mv -f "$tmp" "$bin"
  trap - EXIT
  say "Installed $bin"

  case ":$PATH:" in
    *":$bin_dir:"*) ;;
    *) say "Add $bin_dir to your PATH to run hosting-gpu-agent pause and resume by name." ;;
  esac

  run_command="\"\$HOME/.local/bin/hosting-gpu-agent\" run --coordinator $agent_socket$update_flag"

  systemd_escape() { printf '%s' "$1" | sed 's/[\\"]/\\&/g; s/%/%%/g'; }
  xml_escape() { printf '%s' "$1" | sed 's/\&/\&amp;/g; s/</\&lt;/g; s/>/\&gt;/g'; }

  install_systemd() {
    unit_dir=${XDG_CONFIG_HOME:-$HOME/.config}/systemd/user
    unit=$unit_dir/hosting-gpu-agent.service
    mkdir -p "$unit_dir"
    cat >"$unit" <<EOF
[Unit]
Description=hosting-gpu agent, sharing this machine with $coordinator

[Service]
ExecStart=:"$(systemd_escape "$bin")" run --coordinator $agent_socket$update_flag
Environment="PATH=$(systemd_escape "$PATH")"
Restart=always
RestartSec=5

[Install]
WantedBy=default.target
EOF
    systemctl --user daemon-reload
    systemctl --user enable hosting-gpu-agent.service
    systemctl --user restart hosting-gpu-agent.service
    say "Started the hosting-gpu-agent user service ($unit)."
    say "  Logs:   journalctl --user -u hosting-gpu-agent -f"
    say "  Stop:   systemctl --user disable --now hosting-gpu-agent"
    if [ "$(loginctl show-user "$(id -un)" -p Linger --value 2>/dev/null)" != yes ]; then
      say "To keep sharing while you're logged out, run: loginctl enable-linger $(id -un)"
    fi
  }

  install_launchd() {
    label=local.hosting-gpu.agent
    plist=$HOME/Library/LaunchAgents/$label.plist
    log=$HOME/Library/Logs/hosting-gpu-agent.log
    mkdir -p "$HOME/Library/LaunchAgents" "$HOME/Library/Logs"
    cat >"$plist" <<EOF
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>Label</key><string>$label</string>
  <key>ProgramArguments</key>
  <array>
    <string>$(xml_escape "$bin")</string>
    <string>run</string>
    <string>--coordinator</string>
    <string>$agent_socket</string>${update_flag:+
    <string>--no-auto-update</string>}
  </array>
  <key>EnvironmentVariables</key>
  <dict><key>PATH</key><string>$(xml_escape "$PATH")</string></dict>
  <key>RunAtLoad</key><true/>
  <key>KeepAlive</key><true/>
  <key>StandardOutPath</key><string>$(xml_escape "$log")</string>
  <key>StandardErrorPath</key><string>$(xml_escape "$log")</string>
</dict>
</plist>
EOF
    domain=gui/$(id -u)
    launchctl bootout "$domain/$label" 2>/dev/null || true
    remaining=10
    while launchctl print "$domain/$label" >/dev/null 2>&1; do
      [ "$remaining" -gt 0 ] || fail "timed out waiting for $label to unload"
      sleep 1
      remaining=$((remaining - 1))
    done
    launchctl bootstrap "$domain" "$plist"
    say "Started the $label launch agent ($plist)."
    say "  Logs:   tail -f $log"
    say "  Stop:   launchctl bootout $domain/$label"
  }

  if [ "$service" = 0 ]; then
    say "Start the agent with:"
    say "  $run_command"
  elif [ "$os" = linux ] && command -v systemctl >/dev/null 2>&1 &&
    systemctl --user show-environment >/dev/null 2>&1; then
    install_systemd
  elif [ "$os" = macos ] && launchctl print "gui/$(id -u)" >/dev/null 2>&1; then
    install_launchd
  else
    say "No user service session here, so start the agent yourself:"
    say "  $run_command"
  fi
  say "This machine shows up at $coordinator within a few seconds of the agent starting."
}

main "$@"
