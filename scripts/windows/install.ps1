<#
.SYNOPSIS
    Installs or uninstalls the P2P Remote Windows agent and system tray companion.

.DESCRIPTION
    Writes agent.toml (no hardcoded secrets), optionally downloads release binaries
    from -BaseUrl, optionally downloads wintun.dll ONLY when -EnableTun is explicitly
    specified, registers the P2PRemoteAgent Scheduled Task (zero NSSM dependency),
    and creates a Startup shortcut for p2p-tray.exe.
#>
[CmdletBinding()]
param(
    [string]$ControllerUrl = "",
    [string]$Token = "",
    [string]$DeviceName = $env:COMPUTERNAME,
    [string]$InstallDir = "$env:ProgramFiles\P2PRemote",
    [string]$BaseUrl = "",
    [switch]$EnableTun,
    [switch]$NoStart,
    [switch]$Uninstall
)

Set-StrictMode -Version Latest
$ErrorActionPreference = "Stop"

$TaskName = "P2PRemoteAgent"
$StartupShortcut = Join-Path "$env:APPDATA\Microsoft\Windows\Start Menu\Programs\Startup" "P2PRemoteTray.lnk"
$ConfigPath = Join-Path $InstallDir "agent.toml"
$AgentExe = Join-Path $InstallDir "p2p-agent.exe"
$TrayExe = Join-Path $InstallDir "p2p-tray.exe"
$WintunDll = Join-Path $InstallDir "wintun.dll"

function Escape-TomlString {
    param([string]$Value)
    return $Value.Replace('\', '\\').Replace('"', '\"').Replace("`r", '\r').Replace("`n", '\n')
}

function Invoke-Uninstall {
    Write-Host "Uninstalling $TaskName..."

    $existingTask = Get-ScheduledTask -TaskName $TaskName -ErrorAction SilentlyContinue
    if ($null -ne $existingTask) {
        Stop-ScheduledTask -TaskName $TaskName -ErrorAction SilentlyContinue
        Unregister-ScheduledTask -TaskName $TaskName -Confirm:$false
        Write-Host "Removed scheduled task: $TaskName"
    } else {
        Write-Host "Scheduled task not found: $TaskName"
    }

    if (Test-Path $StartupShortcut) {
        Remove-Item -Path $StartupShortcut -Force
        Write-Host "Removed tray startup shortcut: $StartupShortcut"
    }

    Get-Process -Name "p2p-tray", "p2p-agent" -ErrorAction SilentlyContinue | Stop-Process -Force -ErrorAction SilentlyContinue

    if (Test-Path $InstallDir) {
        Remove-Item -Path $InstallDir -Recurse -Force
        Write-Host "Removed install directory: $InstallDir"
    }

    Write-Host "Uninstall complete."
}

if ($Uninstall) {
    Invoke-Uninstall
    exit 0
}

if ([string]::IsNullOrWhiteSpace($ControllerUrl)) {
    throw "Parameter -ControllerUrl is required when installing."
}
if ([string]::IsNullOrWhiteSpace($Token)) {
    throw "Parameter -Token is required when installing."
}

if (-not (Test-Path $InstallDir)) {
    New-Item -ItemType Directory -Path $InstallDir -Force | Out-Null
}

if (-not [string]::IsNullOrWhiteSpace($BaseUrl)) {
    $TrimmedBase = $BaseUrl.TrimEnd('/')
    Write-Host "Downloading binaries from $TrimmedBase..."
    Invoke-WebRequest -Uri "$TrimmedBase/p2p-agent.exe" -OutFile $AgentExe -UseBasicParsing
    Invoke-WebRequest -Uri "$TrimmedBase/p2p-tray.exe" -OutFile $TrayExe -UseBasicParsing

    if ($EnableTun) {
        Write-Host "EnableTun requested: downloading wintun.dll..."
        Invoke-WebRequest -Uri "$TrimmedBase/wintun.dll" -OutFile $WintunDll -UseBasicParsing
    }
} elseif ($EnableTun -and -not (Test-Path $WintunDll)) {
    Write-Warning "EnableTun is set, but -BaseUrl was not provided and $WintunDll does not exist. Place wintun.dll in $InstallDir before starting TUN mode."
}

$TunBool = if ($EnableTun) { "true" } else { "false" }
$TomlContent = @"
controller_url = "$(Escape-TomlString $ControllerUrl)"
token = "$(Escape-TomlString $Token)"
device_name = "$(Escape-TomlString $DeviceName)"
local_api_addr = "127.0.0.1:18800"
tun_enabled = $TunBool
power_dry_run = true
"@

Set-Content -Path $ConfigPath -Value $TomlContent -Encoding UTF8
Write-Host "Wrote configuration to $ConfigPath (tun_enabled = $TunBool)"

$Action = New-ScheduledTaskAction -Execute $AgentExe -Argument "--config `"$ConfigPath`"" -WorkingDirectory $InstallDir
$Trigger = New-ScheduledTaskTrigger -AtStartup
$Settings = New-ScheduledTaskSettingsSet `
    -AllowStartIfOnBatteries `
    -DontStopIfGoingOnBatteries `
    -StartWhenAvailable `
    -RestartCount 5 `
    -RestartInterval (New-TimeSpan -Minutes 1) `
    -ExecutionTimeLimit ([TimeSpan]::Zero)

Register-ScheduledTask `
    -TaskName $TaskName `
    -Action $Action `
    -Trigger $Trigger `
    -Settings $Settings `
    -Description "P2P Remote zero-relay background agent" `
    -Force | Out-Null
Write-Host "Registered scheduled task: $TaskName"

if (Test-Path $TrayExe) {
    $WshShell = New-Object -ComObject WScript.Shell
    $Shortcut = $WshShell.CreateShortcut($StartupShortcut)
    $Shortcut.TargetPath = $TrayExe
    $Shortcut.Arguments = "--console-url `"$ControllerUrl`""
    $Shortcut.WorkingDirectory = $InstallDir
    $Shortcut.Description = "P2P Remote System Tray"
    $Shortcut.Save()
    Write-Host "Created tray autostart shortcut: $StartupShortcut"
}

if (-not $NoStart) {
    Start-ScheduledTask -TaskName $TaskName
    Write-Host "Started scheduled task: $TaskName"
} else {
    Write-Host "Skipping immediate start due to -NoStart."
}
