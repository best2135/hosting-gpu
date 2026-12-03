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
    $user = [Security.Principal.WindowsIdentity]::GetCurrent()
    $taskName = "hosting-gpu-agent-$($user.User.Value)"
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
    Stop-ScheduledTask -TaskName $taskName -ErrorAction SilentlyContinue
    $running = @(Get-Process -Name 'hosting-gpu-agent' -ErrorAction SilentlyContinue | Where-Object { $_.Path -eq $exe })
    if ($running) {
        $running | Stop-Process -Force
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
    try {
        $command = "$runCommand *>> $(& $quote $log); exit `$LASTEXITCODE"
        $encoded = [Convert]::ToBase64String([Text.Encoding]::Unicode.GetBytes($command))
        $action = New-ScheduledTaskAction -Execute 'powershell.exe' -Argument "-NoProfile -WindowStyle Hidden -EncodedCommand $encoded"
        $me = $user.Name
        $trigger = New-ScheduledTaskTrigger -AtLogOn -User $me
        $principal = New-ScheduledTaskPrincipal -UserId $me -LogonType Interactive -RunLevel Limited
        $settings = New-ScheduledTaskSettingsSet -AllowStartIfOnBatteries -DontStopIfGoingOnBatteries `
            -ExecutionTimeLimit ([TimeSpan]::Zero) -RestartCount 999 -RestartInterval (New-TimeSpan -Minutes 1) `
            -MultipleInstances IgnoreNew
        Register-ScheduledTask -TaskName $taskName -Action $action -Trigger $trigger -Principal $principal `
            -Settings $settings -Force | Out-Null
        Start-ScheduledTask -TaskName $taskName
        Write-Host "The agent is running and starts at every logon (Task Scheduler: $taskName)."
        Write-Host "  Log:   Get-Content -Wait '$log'"
        Write-Host "  Stop:  Unregister-ScheduledTask -TaskName $taskName -Confirm:`$false; Stop-Process -Name hosting-gpu-agent"
    } catch {
        Write-Warning "Couldn't register a logon task: $_"
        Write-Host 'Start the agent yourself with:'
        Write-Host "  $runCommand"
    }
    Write-Host "This machine shows up at $Coordinator within a few seconds of the agent starting."
}
