<#
.SYNOPSIS
    Installs or uninstalls the P2P Remote Windows agent and system tray companion.

.DESCRIPTION
    Writes agent.toml as UTF-8 without BOM using AgentConfig keys (master_token,
    local_api_listen), downloads release binaries from the official repository
    (or -BaseUrl / $env:P2P_BASE_URL), optionally downloads wintun.dll ONLY when
    -EnableTun is explicitly specified, registers the P2PRemoteAgent Scheduled Task
    (zero NSSM dependency), and creates a Startup shortcut for p2p-tray.exe.

    Supports both named parameters and environment variables so
    `irm ... | iex` works seamlessly:
      $env:P2P_CONTROLLER = "https://controller.example.com"
      $env:P2P_TOKEN = "<master-token>"
      irm https://controller.example.com/install/windows.ps1 | iex
#>
[CmdletBinding()]
param(
    [string]$ControllerUrl = "",
    [string]$Token = "",
    [string]$DeviceName = "",
    [string]$InstallDir = "",
    [string]$BaseUrl = "",
    [string]$LocalApiListen = "127.0.0.1:18800",
    [switch]$EnableTun,
    [switch]$NoStart,
    [switch]$Uninstall
)

Set-StrictMode -Version Latest
$ErrorActionPreference = "Stop"

$DefaultRepoBaseUrl = "https://github.com/2061969365/p2p-remote/releases/latest/download"
$AgentArtifact = "p2p-agent-windows-x86_64.exe"
$TrayArtifact = "p2p-tray-windows-x86_64.exe"

# Resolve environment variable fallbacks cleanly under StrictMode.
if ([string]::IsNullOrWhiteSpace($ControllerUrl)) {
    $ControllerUrl = [Environment]::GetEnvironmentVariable("P2P_CONTROLLER")
}
if ([string]::IsNullOrWhiteSpace($Token)) {
    $Token = [Environment]::GetEnvironmentVariable("P2P_TOKEN")
}
if ([string]::IsNullOrWhiteSpace($DeviceName)) {
    $envDevice = [Environment]::GetEnvironmentVariable("P2P_DEVICE_NAME")
    if (-not [string]::IsNullOrWhiteSpace($envDevice)) {
        $DeviceName = $envDevice
    } else {
        $DeviceName = $env:COMPUTERNAME
    }
}
if ([string]::IsNullOrWhiteSpace($InstallDir)) {
    $envDir = [Environment]::GetEnvironmentVariable("P2P_INSTALL_DIR")
    if (-not [string]::IsNullOrWhiteSpace($envDir)) {
        $InstallDir = $envDir
    } else {
        $InstallDir = Join-Path $env:ProgramFiles "P2PRemote"
    }
}
if ([string]::IsNullOrWhiteSpace($BaseUrl)) {
    $envBase = [Environment]::GetEnvironmentVariable("P2P_BASE_URL")
    if (-not [string]::IsNullOrWhiteSpace($envBase)) {
        $BaseUrl = $envBase
    } else {
        $BaseUrl = $DefaultRepoBaseUrl
    }
}
if ([string]::IsNullOrWhiteSpace($LocalApiListen)) {
    $LocalApiListen = "127.0.0.1:18800"
}

$TaskName = "P2PRemoteAgent"
$StartupShortcut = Join-Path "$env:APPDATA\Microsoft\Windows\Start Menu\Programs\Startup" "P2PRemoteTray.lnk"
$ConfigPath = Join-Path $InstallDir "agent.toml"
$AgentExe = Join-Path $InstallDir "p2p-agent.exe"
$TrayExe = Join-Path $InstallDir "p2p-tray.exe"
$WintunDll = Join-Path $InstallDir "wintun.dll"

function Escape-TomlString {
    param([string]$Value)
    if ($null -eq $Value) { return "" }
    $sb = New-Object System.Text.StringBuilder
    foreach ($ch in $Value.ToCharArray()) {
        switch ([int][char]$ch) {
            0x5C { [void]$sb.Append('\\') }   # \
            0x22 { [void]$sb.Append('\"') }   # "
            0x08 { [void]$sb.Append('\b') }   # backspace
            0x0C { [void]$sb.Append('\f') }   # form feed
            0x0A { [void]$sb.Append('\n') }   # LF
            0x0D { [void]$sb.Append('\r') }   # CR
            0x09 { [void]$sb.Append('\t') }   # tab
            default {
                if ([int][char]$ch -lt 0x20) {
                    [void]$sb.Append(('\u{0:x4}' -f [int][char]$ch))
                } else {
                    [void]$sb.Append($ch)
                }
            }
        }
    }
    return $sb.ToString()
}

function Test-Sha256IfListed {
    param(
        [string]$FilePath,
        [string]$ArtifactName,
        [string]$SumsContent
    )
    if ([string]::IsNullOrWhiteSpace($SumsContent)) { return }
    foreach ($line in ($SumsContent -split "`r?`n")) {
        $trimmed = $line.Trim()
        if ($trimmed -match '^([0-9a-fA-F]{64})\s+\*?(.+)$') {
            $expected = $Matches[1].ToLowerInvariant()
            $name = $Matches[2].Trim()
            if ($name -eq $ArtifactName) {
                $actual = (Get-FileHash -Path $FilePath -Algorithm SHA256).Hash.ToLowerInvariant()
                if ($actual -ne $expected) {
                    throw "SHA-256 mismatch for ${ArtifactName}: expected $expected, got $actual"
                }
                Write-Host "SHA-256 verified OK for $ArtifactName"
                return
            }
        }
    }
    Write-Warning "$ArtifactName not listed in SHA256SUMS.txt; skipping checksum verification."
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
    return
}

if ([string]::IsNullOrWhiteSpace($ControllerUrl)) {
    throw "Controller URL is required. Pass -ControllerUrl or set `$env:P2P_CONTROLLER."
}
if ([string]::IsNullOrWhiteSpace($Token)) {
    throw "Master token is required. Pass -Token or set `$env:P2P_TOKEN."
}

if (-not (Test-Path $InstallDir)) {
    New-Item -ItemType Directory -Path $InstallDir -Force | Out-Null
}

if (-not [string]::IsNullOrWhiteSpace($BaseUrl)) {
    $TrimmedBase = $BaseUrl.TrimEnd('/')
    $SumsContent = ""
    try {
        $SumsResp = Invoke-WebRequest -Uri "$TrimmedBase/SHA256SUMS.txt" -UseBasicParsing -ErrorAction Stop
        $SumsContent = [string]$SumsResp.Content
    } catch {
        Write-Warning "SHA256SUMS.txt not available at $TrimmedBase; skipping checksum verification."
    }

    Write-Host "Downloading $AgentArtifact from $TrimmedBase..."
    Invoke-WebRequest -Uri "$TrimmedBase/$AgentArtifact" -OutFile $AgentExe -UseBasicParsing
    Test-Sha256IfListed -FilePath $AgentExe -ArtifactName $AgentArtifact -SumsContent $SumsContent

    Write-Host "Downloading $TrayArtifact from $TrimmedBase..."
    try {
        Invoke-WebRequest -Uri "$TrimmedBase/$TrayArtifact" -OutFile $TrayExe -UseBasicParsing
        Test-Sha256IfListed -FilePath $TrayExe -ArtifactName $TrayArtifact -SumsContent $SumsContent
    } catch {
        Write-Warning "Optional tray binary $TrayArtifact could not be downloaded: $($_.Exception.Message)"
    }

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
master_token = "$(Escape-TomlString $Token)"
device_name = "$(Escape-TomlString $DeviceName)"
role = "auto"
local_api_listen = "$(Escape-TomlString $LocalApiListen)"
fs_enabled = true
fs_read_only = false
power_enabled = true
power_dry_run = true
tun_enabled = $TunBool
"@ + "`n"

$Utf8NoBom = New-Object System.Text.UTF8Encoding($false)
[System.IO.File]::WriteAllText($ConfigPath, $TomlContent, $Utf8NoBom)
Write-Host "Wrote configuration to $ConfigPath (UTF-8 without BOM, tun_enabled = $TunBool)"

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
    $Shortcut.Arguments = "--config `"$ConfigPath`" --agent-api `"http://$LocalApiListen`" --console-url `"$ControllerUrl`""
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
