param(
    [switch]$SkipBuild,
    [string]$IsccPath = ""
)

$ErrorActionPreference = "Stop"

$RootDir = (Resolve-Path (Join-Path $PSScriptRoot "..")).Path
Set-Location $RootDir

function Get-WorkspaceVersion {
    param([string]$CargoTomlPath)
    $content = Get-Content -Path $CargoTomlPath -Encoding UTF8
    $inWorkspacePackage = $false
    foreach ($line in $content) {
        $trimmed = $line.Trim()
        if ($trimmed -match '^\[(.+)\]$') {
            $inWorkspacePackage = ($Matches[1] -eq 'workspace.package')
            continue
        }
        if ($inWorkspacePackage -and $trimmed -match '^version\s*=\s*"([^"]+)"') {
            return $Matches[1]
        }
    }
    throw "Could not determine [workspace.package].version from $CargoTomlPath"
}

$Version = Get-WorkspaceVersion -CargoTomlPath (Join-Path $RootDir "Cargo.toml")
$StageExe = Join-Path $RootDir "dist\windows\lumen.exe"

if (-not (Test-Path $StageExe)) {
    if ($SkipBuild) {
        throw "Staged binary not found at $StageExe and -SkipBuild was specified. Run 'pwsh ./scripts/build-windows.ps1' first or omit -SkipBuild."
    }
    Write-Host "==> $StageExe not found; running pwsh ./scripts/build-windows.ps1..."
    & pwsh ./scripts/build-windows.ps1
    if ($LASTEXITCODE -ne 0) {
        throw "scripts/build-windows.ps1 failed with exit code $LASTEXITCODE"
    }
}

if (-not (Test-Path $StageExe)) {
    throw "Expected staged binary at $StageExe was not found."
}

$Iscc = ""
if ($IsccPath -ne "") {
    if (-not (Test-Path $IsccPath)) {
        throw "Specified ISCC.exe path does not exist: $IsccPath"
    }
    $Iscc = $IsccPath
} else {
    $cmd = Get-Command ISCC.exe -ErrorAction SilentlyContinue
    if ($cmd) {
        $Iscc = $cmd.Source
    } else {
        $candidates = @(
            (Join-Path ${env:ProgramFiles(x86)} "Inno Setup 6\ISCC.exe"),
            (Join-Path $env:ProgramFiles "Inno Setup 6\ISCC.exe")
        )
        foreach ($candidate in $candidates) {
            if ($candidate -and (Test-Path $candidate)) {
                $Iscc = $candidate
                break
            }
        }
    }
}

if ($Iscc -eq "") {
    throw @"
Inno Setup 6 compiler (ISCC.exe) was not found.
Install Inno Setup 6 using one of the following:
  - Chocolatey: choco install innosetup -y
  - Winget:     winget install JRSoftware.InnoSetup
  - Official:   https://jrsoftware.org/isdl.php
Or pass an explicit path via -IsccPath 'C:\path\to\ISCC.exe'.
"@
}

$IssPath = Join-Path $RootDir "scripts\installer\lumen.iss"
if (-not (Test-Path $IssPath)) {
    throw "Installer script not found at $IssPath"
}

Write-Host "==> Building Windows installer (version $Version) with $Iscc..."
& $Iscc "/DAppVersion=$Version" $IssPath
if ($LASTEXITCODE -ne 0) {
    throw "ISCC.exe failed with exit code $LASTEXITCODE"
}

$OutExe = Join-Path $RootDir "dist\lumen-$Version-x64-setup.exe"
if (-not (Test-Path $OutExe)) {
    throw "Expected installer was not created at $OutExe"
}

$ExeBytes = (Get-Item $OutExe).Length
Write-Host ("==> Created Windows installer: {0} ({1:N2} MB)" -f $OutExe, ($ExeBytes / 1MB))
