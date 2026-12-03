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
    # HOSTING_GPU_URL wins over that file. Drop an old user setting so new terminals use the file.
    $stale = [Environment]::GetEnvironmentVariable('HOSTING_GPU_URL', 'User')
    if ($stale) {
        [Environment]::SetEnvironmentVariable('HOSTING_GPU_URL', $null, 'User')
        if ($env:HOSTING_GPU_URL -eq $stale) { Remove-Item Env:HOSTING_GPU_URL }
        Write-Host "Removed your HOSTING_GPU_URL setting ($stale), so the saved address applies"
    }

    # Each registration pins the coordinator, so a HOSTING_GPU_URL left in the environment
    # can't point the MCP server at another farm. Each returns whether it worked.
    $register = {
        param($name, $remove, $add)
        # npm installs a .ps1 shim that a Restricted execution policy blocks, next to a .cmd that runs.
        $commands = @(Get-Command $name -CommandType Application -ErrorAction SilentlyContinue) +
            @(Get-Command $name -ErrorAction SilentlyContinue)
        $command = @($commands | Where-Object { $_.Extension -in '.exe', '.cmd', '.bat' }) + $commands | Select-Object -First 1
        if (-not $command) { return }
        $path = if ($command.Source) { $command.Source } else { $command.Name }
        # Windows PowerShell turns a native command's stderr into errors, which 'Stop' would throw.
        $ErrorActionPreference = 'Continue'
        try {
            & $path @remove 2>&1 | Out-Null
            $global:LASTEXITCODE = 0
            $records = @(& $path @add 2>&1)
            $output = ($records | ForEach-Object { if ($_ -is [Management.Automation.ErrorRecord]) { $_.Exception.Message } else { "$_" } }) -join "`n"
            # A native command's stderr arrives as RemoteException records; anything else, such
            # as a script the execution policy blocks, is a failure.
            $errors = @($records | Where-Object {
                    $_ -is [Management.Automation.ErrorRecord] -and $_.Exception -isnot [Management.Automation.RemoteException]
                })
            $ok = $LASTEXITCODE -eq 0 -and $errors.Count -eq 0
        } catch {
            $output = $_.Exception.Message
            $ok = $false
        }
        if ($ok) {
            Write-Host "Registered the MCP server with $name"
        } else {
            $retry = @($path) + $add | ForEach-Object { if ($_ -match '[\s''"]') { "'$($_ -replace "'", "''")'" } else { $_ } }
            Write-Warning "Couldn't register the MCP server with ${name}: $("$output".Trim())`nTo retry, run: & $($retry -join ' ')"
        }
        $ok
    }
    $pin = "HOSTING_GPU_URL=$Coordinator"
    $results = @(
        & $register 'claude' @('mcp', 'remove', '--scope', 'user', 'hosting-gpu') @('mcp', 'add', 'hosting-gpu', '--scope', 'user', '-e', $pin, '--', $exe, 'mcp')
        & $register 'codex' @('mcp', 'remove', 'hosting-gpu') @('mcp', 'add', 'hosting-gpu', '--env', $pin, '--', $exe, 'mcp')
    )

    $gemini = Join-Path $HOME '.gemini'
    if (Test-Path -LiteralPath $gemini) {
        $configPath = Join-Path $gemini 'config\mcp_config.json'
        try {
            New-Item -ItemType Directory -Force -Path (Split-Path $configPath) | Out-Null
            $text = if (Test-Path -LiteralPath $configPath) { [IO.File]::ReadAllText($configPath).Trim() } else { '' }
            $config = if ($text) { $text | ConvertFrom-Json } else { [pscustomobject]@{} }
            if (-not $config.PSObject.Properties['mcpServers']) {
                $config | Add-Member -NotePropertyName mcpServers -NotePropertyValue ([pscustomobject]@{})
            }
            $server = [pscustomobject]@{ command = $exe; args = @('mcp'); env = [pscustomobject]@{ HOSTING_GPU_URL = $Coordinator } }
            # PowerShell matches property names case-insensitively, so look for the exact one.
            $existing = @($config.mcpServers.PSObject.Properties | Where-Object { $_.Name -eq 'hosting-gpu' })
            $exact = $existing | Where-Object { $_.Name -ceq 'hosting-gpu' }
            if ($exact) {
                $exact.Value = $server
            } elseif ($existing) {
                throw "it already has a server named '$($existing[0].Name)', which this installer leaves alone. Rename or remove it in $configPath, then run this installer again."
            } else {
                $config.mcpServers | Add-Member -NotePropertyName 'hosting-gpu' -NotePropertyValue $server
            }
            [IO.File]::WriteAllText($configPath, ($config | ConvertTo-Json -Depth 20), $utf8)
            Write-Host 'Registered the MCP server with Antigravity'
            $results += $true
        } catch {
            Write-Warning "Couldn't register the MCP server with Antigravity: $($_.Exception.Message)"
            $results += $false
        }
    }

    # The skill tells agents when to reach for the MCP tools.
    try {
        $skill = (Invoke-WebRequest -UseBasicParsing -Uri "$Coordinator/download/hosting-gpu-skill.md").Content
        foreach ($homeDir in @('.agents', '.claude', '.codex', '.gemini\config')) {
            if ($homeDir -ne '.agents' -and -not (Test-Path -LiteralPath (Join-Path $HOME $homeDir))) { continue }
            $skillDir = Join-Path $HOME "$homeDir\skills\hosting-gpu"
            New-Item -ItemType Directory -Force -Path $skillDir | Out-Null
            [IO.File]::WriteAllText((Join-Path $skillDir 'SKILL.md'), $skill, $utf8)
            Write-Host "Installed the skill in $skillDir"
        }
    } catch {
        Write-Warning "Couldn't install the skill: $($_.Exception.Message)"
    }

    if ($env:HOSTING_GPU_URL -and $env:HOSTING_GPU_URL -ne $Coordinator) {
        Write-Warning "HOSTING_GPU_URL is set to $env:HOSTING_GPU_URL in this terminal, which overrides the saved address when you run hosting-gpu yourself. The MCP registrations use $Coordinator."
    }
    Write-Host ''
    Write-Host "Done. Check it in a new terminal with: hosting-gpu hosts"
    Write-Host 'Then start a new Claude Code, Codex or Antigravity session and ask it which GPUs are free.'
    Write-Host "For another agent, register this stdio MCP server: `"$exe`" mcp"
    if ($results.Count -gt 0 -and $results -notcontains $true) {
        throw "Couldn't register the MCP server with any agent; see the warnings above."
    }
}
