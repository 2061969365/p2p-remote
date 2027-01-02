<#
.SYNOPSIS
    Installs or uninstalls the P2P Remote Windows agent and system tray companion.

.DESCRIPTION
    Writes agent.toml as UTF-8 without BOM using AgentConfig keys (master_token,
    local_api_listen), downloads release binaries directly from the controller VPS
    (`/api/v1/releases/download/windows-x86_64/{agent,tray}` with SHA-256 check
    against `/api/v1/releases/manifest`, falling back to -BaseUrl / GitHub only if
    needed), registers the P2PRemoteAgent Scheduled Task (zero NSSM dependency),
    and creates a Startup shortcut for p2p-tray.exe.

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
    [switch]$DisableTun,
    [switch]$NoStart,
    [switch]$Uninstall
)

Set-StrictMode -Version Latest
$ErrorActionPreference = "Stop"

# Ensure TLS 1.2 is enabled on Windows PowerShell 5.1 so HTTPS requests never abort.
try {
    [Net.ServicePointManager]::SecurityProtocol = [Net.ServicePointManager]::SecurityProtocol -bor 3072
} catch {
    # Ignore on platforms where SecurityProtocol is managed by the runtime.
}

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
        $InstallDir = Join-Path $env:LOCALAPPDATA "P2PRemote"
    }
}
if ([string]::IsNullOrWhiteSpace($BaseUrl)) {
    $envBase = [Environment]::GetEnvironmentVariable("P2P_BASE_URL")
    if (-not [string]::IsNullOrWhiteSpace($envBase)) {
        $BaseUrl = $envBase
    }
}
if ([string]::IsNullOrWhiteSpace($LocalApiListen)) {
    $LocalApiListen = "127.0.0.1:18800"
}

$TaskName = "P2PRemoteAgent"
$FirewallRuleName = "P2P Remote Agent (UDP)"
$StartupDir = "$env:APPDATA\Microsoft\Windows\Start Menu\Programs\Startup"
$StartupShortcut = Join-Path $StartupDir "P2PRemoteTray.lnk"
$AgentStartupShortcut = Join-Path $StartupDir "P2PRemoteAgent.lnk"
$ConfigPath = Join-Path $InstallDir "agent.toml"
$AgentExe = Join-Path $InstallDir "p2p-agent.exe"
$TrayExe = Join-Path $InstallDir "p2p-tray.exe"
$WintunDll = Join-Path $InstallDir "wintun.dll"

# TUN (Wintun) is enabled by default unless -DisableTun or P2P_DISABLE_TUN=1 is set.
$TunEnabled = $true
if ($DisableTun) {
    $TunEnabled = $false
} else {
    $envDisableTun = [Environment]::GetEnvironmentVariable("P2P_DISABLE_TUN")
    if (-not [string]::IsNullOrWhiteSpace($envDisableTun) -and @("1", "true", "yes") -contains $envDisableTun.Trim().ToLowerInvariant()) {
        $TunEnabled = $false
    }
}
if ($EnableTun) {
    $TunEnabled = $true
}

function Test-IsAdministrator {
    try {
        $identity = [Security.Principal.WindowsIdentity]::GetCurrent()
        $principal = New-Object Security.Principal.WindowsPrincipal($identity)
        return $principal.IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)
    } catch {
        return $false
    }
}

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

function Test-Sha256Expected {
    param(
        [string]$FilePath,
        [string]$Label,
        [string]$ExpectedSha256
    )
    if ([string]::IsNullOrWhiteSpace($ExpectedSha256)) { return }
    $expected = $ExpectedSha256.Trim().ToLowerInvariant()
    $actual = (Get-FileHash -Path $FilePath -Algorithm SHA256).Hash.ToLowerInvariant()
    if ($actual -ne $expected) {
        throw "SHA-256 mismatch for ${Label}: expected $expected, got $actual"
    }
    Write-Host "SHA-256 verified OK for $Label"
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
                Test-Sha256Expected -FilePath $FilePath -Label $ArtifactName -ExpectedSha256 $expected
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
        Unregister-ScheduledTask -TaskName $TaskName -Confirm:$false -ErrorAction SilentlyContinue
        Write-Host "Removed scheduled task: $TaskName"
    } else {
        Write-Host "Scheduled task not found: $TaskName"
    }

    foreach ($lnk in @($StartupShortcut, $AgentStartupShortcut)) {
        if (Test-Path $lnk) {
            Remove-Item -Path $lnk -Force -ErrorAction SilentlyContinue
            Write-Host "Removed startup shortcut: $lnk"
        }
    }

    Get-Process -Name "p2p-tray", "p2p-tray-windows-x86_64", "p2p-agent", "p2p-agent-windows-x86_64" -ErrorAction SilentlyContinue | Stop-Process -Force -ErrorAction SilentlyContinue

    try {
        Remove-NetFirewallRule -DisplayName $FirewallRuleName -ErrorAction SilentlyContinue | Out-Null
    } catch {}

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

# Stop existing processes before overwriting binaries so re-installs never hit file locks.
try {
    Stop-ScheduledTask -TaskName $TaskName -ErrorAction SilentlyContinue
} catch {}
Get-Process -Name "p2p-agent", "p2p-agent-windows-x86_64", "p2p-tray", "p2p-tray-windows-x86_64" -ErrorAction SilentlyContinue | Stop-Process -Force -ErrorAction SilentlyContinue
Start-Sleep -Milliseconds 600

$CtrlBase = $ControllerUrl.TrimEnd('/')
$AuthHeaders = @{ Authorization = "Bearer $Token" }
$DownloadedFromController = $false

if ([string]::IsNullOrWhiteSpace($BaseUrl)) {
    $ExpectedAgentSha = ""
    $ExpectedTraySha = ""
    $ExpectedWintunSha = ""
    try {
        $ManifestResp = Invoke-RestMethod -Uri "$CtrlBase/api/v1/releases/manifest" -Headers $AuthHeaders -TimeoutSec 15 -ErrorAction Stop
        $WinTarget = $ManifestResp.manifest.targets.'windows-x86_64'
        if ($null -ne $WinTarget -and $null -ne $WinTarget.artifacts) {
            if ($null -ne $WinTarget.artifacts.agent) { $ExpectedAgentSha = [string]$WinTarget.artifacts.agent.sha256 }
            if ($null -ne $WinTarget.artifacts.tray) { $ExpectedTraySha = [string]$WinTarget.artifacts.tray.sha256 }
            if ($null -ne $WinTarget.artifacts.wintun) { $ExpectedWintunSha = [string]$WinTarget.artifacts.wintun.sha256 }
        }
    } catch {
        Write-Warning "Could not fetch controller release manifest: $($_.Exception.Message)"
    }

    try {
        $AgentUrl = "$CtrlBase/api/v1/releases/download/windows-x86_64/agent"
        Write-Host "Downloading $AgentArtifact from controller ($AgentUrl)..."
        Invoke-WebRequest -Uri $AgentUrl -Headers $AuthHeaders -OutFile $AgentExe -UseBasicParsing -TimeoutSec 120
        Test-Sha256Expected -FilePath $AgentExe -Label $AgentArtifact -ExpectedSha256 $ExpectedAgentSha
        $DownloadedFromController = $true

        $TrayUrl = "$CtrlBase/api/v1/releases/download/windows-x86_64/tray"
        Write-Host "Downloading $TrayArtifact from controller..."
        try {
            Invoke-WebRequest -Uri $TrayUrl -Headers $AuthHeaders -OutFile $TrayExe -UseBasicParsing -TimeoutSec 120
            Test-Sha256Expected -FilePath $TrayExe -Label $TrayArtifact -ExpectedSha256 $ExpectedTraySha
        } catch {
            Write-Warning "Optional tray binary $TrayArtifact could not be downloaded from controller: $($_.Exception.Message)"
        }

        if ($TunEnabled) {
            $WintunUrl = "$CtrlBase/api/v1/releases/download/windows-x86_64/wintun"
            Write-Host "Downloading wintun.dll from controller..."
            try {
                Invoke-WebRequest -Uri $WintunUrl -Headers $AuthHeaders -OutFile $WintunDll -UseBasicParsing -TimeoutSec 60
                Test-Sha256Expected -FilePath $WintunDll -Label "wintun.dll" -ExpectedSha256 $ExpectedWintunSha
            } catch {
                Write-Warning "wintun.dll could not be downloaded from controller ($($_.Exception.Message)); TUN requires wintun.dll in $InstallDir."
            }
        }
    } catch {
        Write-Warning "Controller download failed ($($_.Exception.Message)); falling back to GitHub Releases..."
        $BaseUrl = $DefaultRepoBaseUrl
    }
}

if (-not $DownloadedFromController -and -not [string]::IsNullOrWhiteSpace($BaseUrl)) {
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

    if ($TunEnabled) {
        Write-Host "Downloading wintun.dll from $TrimmedBase..."
        try {
            Invoke-WebRequest -Uri "$TrimmedBase/wintun.dll" -OutFile $WintunDll -UseBasicParsing
        } catch {
            Write-Warning "Could not download wintun.dll from $TrimmedBase ($($_.Exception.Message))."
        }
    }
} elseif ($TunEnabled -and -not (Test-Path $WintunDll)) {
    Write-Warning "TUN is enabled, but $WintunDll does not exist. Place wintun.dll in $InstallDir before starting TUN mode."
}

function Resolve-StableDeviceId {
    param(
        [string]$ConfigFile,
        [string]$Directory
    )
    if (Test-Path $ConfigFile) {
        try {
            $lines = Get-Content -Path $ConfigFile -ErrorAction Stop
            foreach ($line in $lines) {
                $trimmed = $line.Trim().TrimStart([char]0xFEFF)
                if ([string]::IsNullOrWhiteSpace($trimmed) -or $trimmed.StartsWith('#')) { continue }
                if ($trimmed.StartsWith('[')) { break }
                if ($trimmed -match '^device_id\s*=\s*"([^"]+)"') {
                    $val = $Matches[1].Trim()
                    if (-not [string]::IsNullOrWhiteSpace($val)) { return $val }
                } elseif ($trimmed -match "^device_id\s*=\s*'([^']+)'") {
                    $val = $Matches[1].Trim()
                    if (-not [string]::IsNullOrWhiteSpace($val)) { return $val }
                }
            }
        } catch {}
    }

    $companionPath = Join-Path $Directory "device_id"
    if (Test-Path $companionPath) {
        try {
            $lines = Get-Content -Path $companionPath -ErrorAction Stop
            foreach ($line in $lines) {
                $val = $line.Trim().TrimStart([char]0xFEFF)
                if (-not [string]::IsNullOrWhiteSpace($val)) { return $val }
            }
        } catch {}
    }

    return "node-" + [Guid]::NewGuid().ToString("N").Substring(0, 12).ToLowerInvariant()
}

$DeviceId = Resolve-StableDeviceId -ConfigFile $ConfigPath -Directory $InstallDir
$TunBool = if ($TunEnabled) { "true" } else { "false" }
$TomlContent = @"
controller_url = "$(Escape-TomlString $ControllerUrl)"
master_token = "$(Escape-TomlString $Token)"
device_id = "$(Escape-TomlString $DeviceId)"
device_name = "$(Escape-TomlString $DeviceName)"
role = "auto"
local_api_listen = "$(Escape-TomlString $LocalApiListen)"
fs_enabled = true
fs_read_only = false
power_enabled = true
power_dry_run = true
tun_enabled = $TunBool
self_update_enabled = true
"@ + "`n"

$Utf8NoBom = New-Object System.Text.UTF8Encoding($false)
[System.IO.File]::WriteAllText($ConfigPath, $TomlContent, $Utf8NoBom)
Write-Host "Wrote configuration to $ConfigPath (UTF-8 without BOM, tun_enabled = $TunBool)"

$IsAdmin = Test-IsAdministrator
if ($IsAdmin) {
    try {
        $AgentExeFull = [System.IO.Path]::GetFullPath($AgentExe)
        Remove-NetFirewallRule -DisplayName $FirewallRuleName -ErrorAction SilentlyContinue | Out-Null
        # Also remove any auto-created Windows Defender inbound UDP/Any Block rules for this binary,
        # because explicit Block rules take precedence over Allow rules on Windows.
        Get-NetFirewallApplicationFilter -Program $AgentExeFull -ErrorAction SilentlyContinue |
            Get-NetFirewallRule -ErrorAction SilentlyContinue |
            Where-Object {
                $_.Direction -eq 'Inbound' -and
                $_.Action -eq 'Block' -and
                ((Get-NetFirewallPortFilter -AssociatedNetFirewallRule $_ -ErrorAction SilentlyContinue).Protocol -in @('UDP', 'Any'))
            } |
            Remove-NetFirewallRule -ErrorAction SilentlyContinue | Out-Null
        New-NetFirewallRule `
            -DisplayName $FirewallRuleName `
            -Direction Inbound `
            -Program $AgentExeFull `
            -Protocol UDP `
            -Action Allow `
            -Profile Any | Out-Null
        Write-Host "Configured Windows Firewall inbound UDP rule: $FirewallRuleName"
    } catch {
        Write-Warning "Could not configure Windows Firewall rule ($($_.Exception.Message))."
    }
} else {
    Write-Warning "Not running as Administrator: Wintun virtual NIC creation and Windows Firewall rules require an elevated PowerShell window. Re-run as Administrator if TUN does not start."
}

$TaskRegistered = $false
try {
    $Action = New-ScheduledTaskAction -Execute $AgentExe -Argument "--config `"$ConfigPath`"" -WorkingDirectory $InstallDir
    $Trigger = if ($IsAdmin) { New-ScheduledTaskTrigger -AtStartup } else { New-ScheduledTaskTrigger -AtLogOn }
    $Settings = New-ScheduledTaskSettingsSet `
        -AllowStartIfOnBatteries `
        -DontStopIfGoingOnBatteries `
        -StartWhenAvailable `
        -RestartCount 5 `
        -RestartInterval (New-TimeSpan -Minutes 1) `
        -ExecutionTimeLimit ([TimeSpan]::Zero)

    if ($IsAdmin) {
        $Principal = New-ScheduledTaskPrincipal -UserId "SYSTEM" -LogonType ServiceAccount -RunLevel Highest
        Register-ScheduledTask `
            -TaskName $TaskName `
            -Action $Action `
            -Trigger $Trigger `
            -Principal $Principal `
            -Settings $Settings `
            -Description "P2P Remote zero-relay background agent (elevated)" `
            -Force | Out-Null
        Write-Host "Registered elevated scheduled task: $TaskName (SYSTEM / Highest)"
    } else {
        Register-ScheduledTask `
            -TaskName $TaskName `
            -Action $Action `
            -Trigger $Trigger `
            -Settings $Settings `
            -Description "P2P Remote zero-relay background agent" `
            -Force | Out-Null
        Write-Host "Registered user scheduled task: $TaskName"
    }
    $TaskRegistered = $true
} catch {
    Write-Warning "Could not register scheduled task ($($_.Exception.Message)); falling back to Startup shortcut."
    $WshShell = New-Object -ComObject WScript.Shell
    $AgentShortcut = $WshShell.CreateShortcut($AgentStartupShortcut)
    $AgentShortcut.TargetPath = $AgentExe
    $AgentShortcut.Arguments = "--config `"$ConfigPath`""
    $AgentShortcut.WorkingDirectory = $InstallDir
    $AgentShortcut.WindowStyle = 7
    $AgentShortcut.Description = "P2P Remote Background Agent"
    $AgentShortcut.Save()
    Write-Host "Created agent autostart shortcut: $AgentStartupShortcut"
}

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
    if ($TaskRegistered) {
        Start-ScheduledTask -TaskName $TaskName
        Write-Host "Started scheduled task: $TaskName"
    } else {
        Start-Process -FilePath $AgentExe -ArgumentList @("--config", $ConfigPath) -WorkingDirectory $InstallDir -WindowStyle Hidden
        Write-Host "Started p2p-agent in background."
    }
    if (Test-Path $TrayExe) {
        Start-Process -FilePath $TrayExe -ArgumentList @("--config", $ConfigPath, "--agent-api", "http://$LocalApiListen", "--console-url", $ControllerUrl) -WorkingDirectory $InstallDir -WindowStyle Hidden
    }
} else {
    Write-Host "Skipping immediate start due to -NoStart."
}

Write-Host "P2P Remote installation complete!"
