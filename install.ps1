# Installs Twominal on Windows 10 or 11 from its GitHub release, for the current user alone, in
# PowerShell:
#
#   irm https://github.com/two-net/twominal/releases/latest/download/install.ps1 | iex
#
# A release can be named:
#
#   & ([scriptblock]::Create((irm https://github.com/two-net/twominal/releases/latest/download/install.ps1))) v0.1.0
#
# The installer is not signed with a code-signing certificate, so Windows warns before running a
# copy downloaded with a browser. Files PowerShell downloads carry no mark of the web, so this
# copy runs without the warning; in its place, the script checks the installer against the
# release's SHA256SUMS. It installs into %LOCALAPPDATA%\Twominal, with a Start menu shortcut,
# and needs no administrator. Settings ▸ Apps removes it.

param([string]$Version = "")

$ErrorActionPreference = "Stop"
$ProgressPreference = "SilentlyContinue"

$repo = "two-net/twominal"
$installer = "Twominal_x64-setup.exe"

function Fail([string]$message) {
    Write-Host "Twominal install: $message" -ForegroundColor Red
    throw "Twominal was not installed."
}

function Install-Twominal {
    # Windows on Arm runs x64 apps too.
    if (-not [Environment]::Is64BitOperatingSystem) {
        Fail "Twominal needs 64-bit Windows."
    }
    if (Get-Process -Name twominal -ErrorAction SilentlyContinue) {
        Fail "Twominal is running. Quit it, then run this again."
    }

    if ($Version -eq "") {
        $url = "https://github.com/$repo/releases/latest/download"
    } elseif ($Version.StartsWith("v")) {
        $url = "https://github.com/$repo/releases/download/$Version"
    } else {
        $url = "https://github.com/$repo/releases/download/v$Version"
    }

    # Windows PowerShell 5.1 may not offer TLS 1.2 unless asked.
    [Net.ServicePointManager]::SecurityProtocol =
        [Net.ServicePointManager]::SecurityProtocol -bor [Net.SecurityProtocolType]::Tls12

    $tmp = Join-Path ([IO.Path]::GetTempPath()) ("twominal-" + [Guid]::NewGuid())
    New-Item -ItemType Directory -Path $tmp | Out-Null
    try {
        $exe = Join-Path $tmp $installer
        Write-Host "Downloading $url/$installer"
        try {
            Invoke-WebRequest -UseBasicParsing -Uri "$url/$installer" -OutFile $exe
            $sums = (Invoke-WebRequest -UseBasicParsing -Uri "$url/SHA256SUMS").Content
        } catch {
            Fail "could not download from $url ($($_.Exception.Message))"
        }
        if ($sums -is [byte[]]) {
            $sums = [Text.Encoding]::UTF8.GetString($sums)
        }

        $expected = $null
        foreach ($line in $sums -split "`n") {
            if ($line.Trim() -match '^([0-9a-fA-F]{64})\s+\*?(.+)$' -and $Matches[2] -eq $installer) {
                $expected = $Matches[1].ToLowerInvariant()
            }
        }
        if (-not $expected) {
            Fail "SHA256SUMS has no checksum for $installer."
        }
        $actual = (Get-FileHash -Algorithm SHA256 -Path $exe).Hash.ToLowerInvariant()
        if ($actual -ne $expected) {
            Fail "$installer does not match its SHA-256 checksum."
        }

        Write-Host "Installing"
        $process = Start-Process -FilePath $exe -ArgumentList "/S" -Wait -PassThru
        if ($process.ExitCode -ne 0) {
            Fail "the installer stopped with code $($process.ExitCode)."
        }
    } finally {
        Remove-Item -Recurse -Force -Path $tmp -ErrorAction SilentlyContinue
    }

    Write-Host "Installed Twominal in $env:LOCALAPPDATA\Twominal. Open it from the Start menu."
}

Install-Twominal
