# Installs the hosting-gpu agent from the coordinator at __COORDINATOR_HTTP__
# into %LOCALAPPDATA%\hosting-gpu and starts it now and at every logon, so this
# machine shares its GPU whenever you're signed in.
#
#   irm __COORDINATOR_HTTP__/install.ps1 | iex

# A script block keeps these variables out of the caller's session, and errors
# end the install without closing their window.
& {
    $ErrorActionPreference = 'Stop'
    $ProgressPreference = 'SilentlyContinue'
    $Coordinator = '__COORDINATOR_HTTP__'
    $AgentSocket = '__AGENT_SOCKET__'
    $Builds = @{
__BUILDS__    }

    $cpu = if ($env:PROCESSOR_ARCHITEW6432) { $env:PROCESSOR_ARCHITEW6432 } else { $env:PROCESSOR_ARCHITECTURE }
    $arch = switch ($cpu) {
        'AMD64' { 'x86_64' }
        'ARM64' { 'aarch64' }
        default { throw "unsupported CPU $cpu" }
    }
    # Windows 11 on Arm can run x64 programs.
    $candidates = @('x86_64-pc-windows-msvc', 'x86_64-pc-windows-gnu')
    $target = $candidates | Where-Object { $Builds.ContainsKey($_) } | Select-Object -First 1
    if (-not $target) {
        throw ("This coordinator has no Windows agent build for $arch.`n" +
            "Ask the coordinator's owner to run: scripts/build-agent.sh --target x86_64-pc-windows-gnu`n" +
            "Or build it from a hosting-gpu checkout: cargo install --path crates/agent")
    }

    $dir = Join-Path $env:LOCALAPPDATA 'hosting-gpu'
    $exe = Join-Path $dir 'hosting-gpu-agent.exe'
    $log = Join-Path $dir 'agent.log'
    $runKey = 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Run'
    New-Item -ItemType Directory -Force -Path $dir | Out-Null

    $url = "$Coordinator/download/agent/$target"
    $download = "$exe.download"
    Write-Host "Downloading $url"
    Invoke-WebRequest -UseBasicParsing -Uri $url -OutFile $download
    $actual = (Get-FileHash -Algorithm SHA256 -LiteralPath $download).Hash.ToLowerInvariant()
    if ($actual -ne $Builds[$target]) {
        Remove-Item -Force -LiteralPath $download
        throw "Checksum mismatch for $url (expected $($Builds[$target]), got $actual). The build may have just changed; run the installer again."
    }

    # A running agent holds its .exe open, so stop it before replacing it.
    $running = @(Get-Process -Name 'hosting-gpu-agent' -ErrorAction SilentlyContinue | Where-Object { $_.Path -eq $exe })
    if ($running) {
        $running | Stop-Process -Force -ErrorAction SilentlyContinue
        $running | Wait-Process -Timeout 10 -ErrorAction SilentlyContinue
    }
    Move-Item -Force -LiteralPath $download -Destination $exe
    Write-Host "Installed $exe"

    $userPath = [Environment]::GetEnvironmentVariable('Path', 'User')
    if (($userPath -split ';') -notcontains $dir) {
        [Environment]::SetEnvironmentVariable('Path', ((@($userPath, $dir) | Where-Object { $_ }) -join ';'), 'User')
        Write-Host "Added $dir to your PATH. New terminals can run hosting-gpu-agent pause and resume."
    }

    $quote = { param($s) "'" + ($s -replace "'", "''") + "'" }
    $runCommand = "& $(& $quote $exe) run --coordinator $AgentSocket"
    # A per-user Run entry needs no elevation, unlike a Task Scheduler logon trigger.
    # The agent exits with 75 once it has swapped in a new build (or rolled one
    # back), and this loop starts it again. Any other exit, such as Stop-Process,
    # ends the loop.
    $command = "`$env:HOSTING_GPU_AGENT_SUPERVISED = '1'; do { $runCommand *>> $(& $quote $log) } while (`$LASTEXITCODE -eq 75); exit `$LASTEXITCODE"
    $encoded = [Convert]::ToBase64String([Text.Encoding]::Unicode.GetBytes($command))
    $launch = "-NoProfile -WindowStyle Hidden -EncodedCommand $encoded"
    try {
        New-ItemProperty -Path $runKey -Name 'hosting-gpu-agent' -Value "powershell.exe $launch" -PropertyType String -Force | Out-Null
        Start-Process -FilePath 'powershell.exe' -ArgumentList $launch -WindowStyle Hidden
        Write-Host 'The agent is running, starts at every sign-in, and updates itself from the coordinator.'
        Write-Host "  Log:   Get-Content -Wait '$log'"
        Write-Host "  Stop:  Remove-ItemProperty -Path '$runKey' -Name hosting-gpu-agent; Stop-Process -Name hosting-gpu-agent"
        Write-Host "  Keep this build: [Environment]::SetEnvironmentVariable('HOSTING_GPU_NO_AUTO_UPDATE', '1', 'User'), then sign out and in"
    } catch {
        Write-Warning "Couldn't set the agent to start at sign-in: $_"
        Write-Host 'Start the agent yourself with:'
        Write-Host "  $runCommand"
    }
    Write-Host "This machine shows up at $Coordinator within a few seconds of the agent starting."
}
