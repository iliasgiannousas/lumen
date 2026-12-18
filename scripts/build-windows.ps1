$ErrorActionPreference = "Stop"

$RootDir = (Resolve-Path (Join-Path $PSScriptRoot "..")).Path
Set-Location $RootDir

$SvgIcon = Join-Path $RootDir "assets\lumen-icon.svg"
$IcoIcon = Join-Path $RootDir "assets\lumen.ico"

$NeedsIco = (-not (Test-Path $IcoIcon)) -or ((Get-Item $SvgIcon).LastWriteTimeUtc -gt (Get-Item $IcoIcon).LastWriteTimeUtc)
if ($NeedsIco) {
    if (Get-Command magick -ErrorAction SilentlyContinue) {
        Write-Host "==> Generating multi-resolution $IcoIcon..."
        & magick -background none $SvgIcon -define icon:auto-resize=256,128,64,48,32,16 $IcoIcon
    } else {
        Write-Host "==> Skipping .ico generation (ImageMagick 'magick' not found)."
    }
}

Write-Host "==> Building lumen-ui (release)..."
& cargo build --release -p lumen-ui
if ($LASTEXITCODE -ne 0) {
    throw "cargo build --release -p lumen-ui failed with exit code $LASTEXITCODE"
}

$StageDir = Join-Path $RootDir "dist\windows"
if (Test-Path $StageDir) {
    Remove-Item -Recurse -Force $StageDir
}
New-Item -ItemType Directory -Path (Join-Path $StageDir "assets") | Out-Null

$ExeSrc = Join-Path $RootDir "target\release\lumen-ui.exe"
$ExeDst = Join-Path $StageDir "lumen.exe"
Copy-Item $ExeSrc $ExeDst -Force

if (Test-Path $IcoIcon) {
    Copy-Item $IcoIcon (Join-Path $StageDir "assets\lumen.ico") -Force
}

$ZipPath = Join-Path $RootDir "dist\lumen-windows-x64.zip"
Compress-Archive -Path (Join-Path $StageDir "*") -DestinationPath $ZipPath -Force

$ExeBytes = (Get-Item $ExeDst).Length
$ZipBytes = (Get-Item $ZipPath).Length
Write-Host ("==> Staged {0} ({1:N2} MB)" -f $ExeDst, ($ExeBytes / 1MB))
Write-Host ("==> Created {0} ({1:N2} MB)" -f $ZipPath, ($ZipBytes / 1MB))
