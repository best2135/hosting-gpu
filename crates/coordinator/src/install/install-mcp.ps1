# Installs the hosting-gpu CLI and MCP server from the coordinator at
# __COORDINATOR_HTTP__ into %LOCALAPPDATA%\hosting-gpu, then registers it with
# Claude Code, Codex and Antigravity, so they can run work on this farm's GPUs.
#
#   irm __COORDINATOR_HTTP__/install-mcp.ps1 | iex

# A script block keeps these variables out of the caller's session, and errors
# end the install without closing their window.
& {
    $ErrorActionPreference = 'Stop'
    $ProgressPreference = 'SilentlyContinue'
    $Coordinator = '__COORDINATOR_HTTP__'
    $Builds = @{
__BUILDS__    }

    $cpu = if ($env:PROCESSOR_ARCHITEW6432) { $env:PROCESSOR_ARCHITEW6432 } else { $env:PROCESSOR_ARCHITECTURE }
    if ($cpu -ne 'AMD64' -and $cpu -ne 'ARM64') { throw "unsupported CPU $cpu" }
    # Windows 11 on Arm can run x64 programs.
    $target = @('x86_64-pc-windows-msvc', 'x86_64-pc-windows-gnu') | Where-Object { $Builds.ContainsKey($_) } | Select-Object -First 1
    if (-not $target) {
        throw ("This coordinator has no Windows build of the hosting-gpu CLI.`n" +
            "Ask the coordinator's owner to run: scripts/build-agent.sh --target x86_64-pc-windows-gnu`n" +
            "Or build it from a hosting-gpu checkout: cargo install --path crates/cli")
    }

    # PowerShell 5 writes a byte order mark with -Encoding UTF8, which the CLI would read as part of the URL.
    $utf8 = New-Object System.Text.UTF8Encoding $false
    $dir = Join-Path $env:LOCALAPPDATA 'hosting-gpu'
    $exe = Join-Path $dir 'hosting-gpu.exe'
    New-Item -ItemType Directory -Force -Path $dir | Out-Null

    $url = "$Coordinator/download/cli/$target"
    $download = "$exe.download"
    Write-Host "Downloading $url"
    Invoke-WebRequest -UseBasicParsing -Uri $url -OutFile $download
    $actual = (Get-FileHash -Algorithm SHA256 -LiteralPath $download).Hash.ToLowerInvariant()
    if ($actual -ne $Builds[$target]) {
        Remove-Item -Force -LiteralPath $download
        throw "Checksum mismatch for $url (expected $($Builds[$target]), got $actual). The build may have just changed; run the installer again."
    }
    # An open Claude Code or Codex session keeps the old MCP server running, and Windows
    # can rename a running .exe but not replace it.
    $old = "$exe.old"
    Remove-Item -Force -LiteralPath $old -ErrorAction SilentlyContinue
    if (Test-Path -LiteralPath $exe) { Move-Item -Force -LiteralPath $exe -Destination $old }
    Move-Item -Force -LiteralPath $download -Destination $exe
    Remove-Item -Force -LiteralPath $old -ErrorAction SilentlyContinue
    Write-Host "Installed $exe"

    $userPath = [Environment]::GetEnvironmentVariable('Path', 'User')
    if (($userPath -split ';') -notcontains $dir) {
        [Environment]::SetEnvironmentVariable('Path', ((@($userPath, $dir) | Where-Object { $_ }) -join ';'), 'User')
        Write-Host "Added $dir to your PATH. New terminals can run hosting-gpu by name."
    }

    $configDir = Join-Path $HOME '.config\hosting-gpu'
    New-Item -ItemType Directory -Force -Path $configDir | Out-Null
    [IO.File]::WriteAllText((Join-Path $configDir 'coordinator-url'), "$Coordinator`n", $utf8)
    Write-Host "Saved the coordinator address to $configDir\coordinator-url"
    # HOSTING_GPU_URL wins over that file, so an old value would point the CLI elsewhere.
    if ([Environment]::GetEnvironmentVariable('HOSTING_GPU_URL', 'User')) {
        [Environment]::SetEnvironmentVariable('HOSTING_GPU_URL', $Coordinator, 'User')
    }

    # Windows PowerShell turns a native command's stderr into errors, which 'Stop' would throw.
    $register = {
        param($name, $remove, $add)
        if (-not (Get-Command $name -ErrorAction SilentlyContinue)) { return }
        $ErrorActionPreference = 'Continue'
        & $name @remove 2>&1 | Out-Null
        & $name @add 2>&1 | Out-Null
        if ($LASTEXITCODE -eq 0) { Write-Host "Registered the MCP server with $name" }
        else { Write-Warning "Couldn't register with $name. Run: $name $($add -join ' ')" }
    }
    & $register 'claude' @('mcp', 'remove', '--scope', 'user', 'hosting-gpu') @('mcp', 'add', 'hosting-gpu', '--scope', 'user', '--', $exe, 'mcp')
    & $register 'codex' @('mcp', 'remove', 'hosting-gpu') @('mcp', 'add', 'hosting-gpu', '--', $exe, 'mcp')

    $gemini = Join-Path $HOME '.gemini'
    if (Test-Path -LiteralPath $gemini) {
        $configPath = Join-Path $gemini 'config\mcp_config.json'
        New-Item -ItemType Directory -Force -Path (Split-Path $configPath) | Out-Null
        $text = if (Test-Path -LiteralPath $configPath) { [IO.File]::ReadAllText($configPath).Trim() } else { '' }
        $config = if ($text) { $text | ConvertFrom-Json } else { [pscustomobject]@{} }
        if (-not $config.PSObject.Properties['mcpServers']) {
            $config | Add-Member -NotePropertyName mcpServers -NotePropertyValue ([pscustomobject]@{})
        }
        $server = [pscustomobject]@{ command = $exe; args = @('mcp') }
        $config.mcpServers | Add-Member -Force -NotePropertyName 'hosting-gpu' -NotePropertyValue $server
        [IO.File]::WriteAllText($configPath, ($config | ConvertTo-Json -Depth 20), $utf8)
        Write-Host 'Registered the MCP server with Antigravity'
    }

    # The skill tells agents when to reach for the MCP tools.
    $skill = (Invoke-WebRequest -UseBasicParsing -Uri "$Coordinator/download/hosting-gpu-skill.md").Content
    foreach ($homeDir in @('.agents', '.claude', '.codex', '.gemini\config')) {
        if ($homeDir -ne '.agents' -and -not (Test-Path -LiteralPath (Join-Path $HOME $homeDir))) { continue }
        $skillDir = Join-Path $HOME "$homeDir\skills\hosting-gpu"
        New-Item -ItemType Directory -Force -Path $skillDir | Out-Null
        [IO.File]::WriteAllText((Join-Path $skillDir 'SKILL.md'), $skill, $utf8)
        Write-Host "Installed the skill in $skillDir"
    }

    Write-Host ''
    Write-Host "Done. Check it in a new terminal with: hosting-gpu hosts"
    Write-Host 'Then start a new Claude Code, Codex or Antigravity session and ask it which GPUs are free.'
    Write-Host "For another agent, register this stdio MCP server: `"$exe`" mcp"
}
