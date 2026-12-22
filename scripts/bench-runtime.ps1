param(
    [switch]$Build,
    [ValidateRange(1, 1000)][int]$Runs = 5,
    [ValidateRange(1, 3600)][int]$IdleSeconds = 10,
    [switch]$Help
)

$ErrorActionPreference = "Stop"

if ($Help) {
    Write-Host "Usage: .\scripts\bench-runtime.ps1 [-Build] [-Runs 5] [-IdleSeconds 10] [-Help]"
    exit 0
}

$RootDir = (Resolve-Path (Join-Path $PSScriptRoot "..")).Path
Set-Location $RootDir

$BinPath = Join-Path $RootDir "target\release\lumen-ui.exe"
$TempDir = Join-Path ([System.IO.Path]::GetTempPath()) ("lumen-bench-runtime-" + [System.Guid]::NewGuid().ToString("N"))
New-Item -ItemType Directory -Path $TempDir -Force | Out-Null

$ActiveProc = $null

function Stop-ActiveLumenProcess {
    param($Proc)
    if ($null -ne $Proc -and -not $Proc.HasExited) {
        try {
            $null = $Proc.CloseMainWindow()
            if (-not $Proc.WaitForExit(1500)) {
                Stop-Process -Id $Proc.Id -Force -ErrorAction SilentlyContinue
                $Proc.WaitForExit(1500) | Out-Null
            }
        } catch {
            Stop-Process -Id $Proc.Id -Force -ErrorAction SilentlyContinue
        }
    }
}

function Get-Median {
    param([double[]]$Values)
    $Sorted = $Values | Sort-Object
    $Count = $Sorted.Count
    if ($Count -eq 0) {
        throw "No benchmark samples collected"
    }
    if ($Count % 2 -eq 1) {
        return $Sorted[[int](($Count - 1) / 2)]
    } else {
        $hi = [int]($Count / 2)
        return ($Sorted[$hi - 1] + $Sorted[$hi]) / 2.0
    }
}

try {
    if ($Build -or (-not (Test-Path $BinPath))) {
        Write-Host "==> Building lumen-ui (release)..."
        & cargo build --release -p lumen-ui
        if ($LASTEXITCODE -ne 0) {
            throw "cargo build --release -p lumen-ui failed with exit code $LASTEXITCODE"
        }
    }

    $BinBytes = (Get-Item $BinPath).Length
    $BinMiB = $BinBytes / 1MB

    Write-Host "==> Measuring frame-1 startup latency ($Runs runs)..."
    $StartupSamples = New-Object System.Collections.Generic.List[double]
    for ($i = 1; $i -le $Runs; $i++) {
        $LogFile = Join-Path $TempDir "startup_run_$i.log"
        $RunProc = Start-Process -FilePath $BinPath -ArgumentList @(
            "--bench-exit-after-frame",
            "--no-session",
            "--bench-log",
            $LogFile
        ) -Wait -PassThru
        if ($RunProc.ExitCode -ne 0) {
            throw "lumen-ui --bench-exit-after-frame exited with code $($RunProc.ExitCode) on run $i"
        }
        if (-not (Test-Path $LogFile)) {
            throw "Benchmark log $LogFile was not created on run $i"
        }
        $Line = Get-Content -Path $LogFile | Where-Object { $_ -match '^startup_ms=' } | Select-Object -First 1
        if (-not $Line) {
            throw "Failed to parse startup_ms from $LogFile"
        }
        $ValStr = ($Line -replace '^startup_ms=', '').Trim()
        $Val = [double]::Parse($ValStr, [System.Globalization.CultureInfo]::InvariantCulture)
        $StartupSamples.Add($Val)
    }

    $SortedStartup = $StartupSamples.ToArray() | Sort-Object
    $StartupMin = $SortedStartup[0]
    $StartupMax = $SortedStartup[$SortedStartup.Count - 1]
    $StartupMedian = Get-Median -Values $SortedStartup

    function Measure-IdleScenario {
        param(
            [string]$Label,
            [string[]]$ExtraArgs = @()
        )
        Write-Host "==> Measuring ${IdleSeconds}s idle WorkingSet & CPU ($Label)..."
        $ArgList = @("--no-session") + $ExtraArgs
        $script:ActiveProc = Start-Process -FilePath $BinPath -ArgumentList $ArgList -PassThru

        Start-Sleep -Milliseconds 1500
        $script:ActiveProc.Refresh()
        if ($script:ActiveProc.HasExited) {
            throw "lumen-ui exited prematurely during '$Label' settle phase"
        }
        $Cpu0 = $script:ActiveProc.TotalProcessorTime.TotalMilliseconds

        Start-Sleep -Seconds $IdleSeconds
        $script:ActiveProc.Refresh()
        if ($script:ActiveProc.HasExited) {
            throw "lumen-ui exited prematurely during '$Label' idle window"
        }
        $Cpu1 = $script:ActiveProc.TotalProcessorTime.TotalMilliseconds
        $WorkingMiB = $script:ActiveProc.WorkingSet64 / 1MB
        $PeakMiB = $script:ActiveProc.PeakWorkingSet64 / 1MB

        Stop-ActiveLumenProcess -Proc $script:ActiveProc
        $script:ActiveProc = $null

        $CpuDeltaMs = [Math]::Max(0.0, ($Cpu1 - $Cpu0))
        $CpuPct = ($CpuDeltaMs / ($IdleSeconds * 1000.0)) * 100.0

        return [PSCustomObject]@{
            WorkingMiB = $WorkingMiB
            PeakMiB    = $PeakMiB
            CpuDeltaMs = $CpuDeltaMs
            CpuPct     = $CpuPct
        }
    }

    $EmptyStats = Measure-IdleScenario -Label "empty buffer"

    $Temp50kRs = Join-Path $TempDir "synthetic_50k.rs"
    $Utf8NoBom = New-Object System.Text.UTF8Encoding($false)
    $Writer = New-Object System.IO.StreamWriter($Temp50kRs, $false, $Utf8NoBom)
    try {
        $Writer.WriteLine("// Synthetic 50,000-line Rust file for Lumen runtime benchmark")
        for ($line = 2; $line -le 50000; $line++) {
            $Writer.WriteLine(("pub fn bench_fn_{0:D5}(seed: u64) -> u64 {{ seed.wrapping_mul(31).wrapping_add({0}) }}" -f $line))
        }
    } finally {
        $Writer.Dispose()
    }

    $LargeStats = Measure-IdleScenario -Label "50,000-line Rust buffer" -ExtraArgs @($Temp50kRs)

    $Inv = [System.Globalization.CultureInfo]::InvariantCulture
    Write-Output ""
    Write-Output "### Lumen Runtime Benchmarks (Windows)"
    Write-Output ""
    Write-Output "| Metric | Result |"
    Write-Output "| --- | --- |"
    Write-Output ('| Release binary size (`target\release\lumen-ui.exe`) | {0} MiB ({1} bytes) |' -f $BinMiB.ToString("F2", $Inv), $BinBytes)
    Write-Output ('| Frame-1 `startup_ms` ({0} runs: min / median / max) | {1} ms / {2} ms / {3} ms |' -f $Runs, $StartupMin.ToString("F2", $Inv), $StartupMedian.ToString("F2", $Inv), $StartupMax.ToString("F2", $Inv))
    Write-Output ('| Empty buffer `WorkingSet64` / `PeakWorkingSet64` (after {0}s idle) | {1} MiB / {2} MiB |' -f $IdleSeconds, $EmptyStats.WorkingMiB.ToString("F2", $Inv), $EmptyStats.PeakMiB.ToString("F2", $Inv))
    Write-Output ('| Empty buffer {0}s idle CPU delta | {1} ms ({2}%) |' -f $IdleSeconds, $EmptyStats.CpuDeltaMs.ToString("F2", $Inv), $EmptyStats.CpuPct.ToString("F3", $Inv))
    Write-Output ('| 50k-line `.rs` `WorkingSet64` / `PeakWorkingSet64` (after {0}s idle) | {1} MiB / {2} MiB |' -f $IdleSeconds, $LargeStats.WorkingMiB.ToString("F2", $Inv), $LargeStats.PeakMiB.ToString("F2", $Inv))
    Write-Output ('| 50k-line `.rs` {0}s idle CPU delta | {1} ms ({2}%) |' -f $IdleSeconds, $LargeStats.CpuDeltaMs.ToString("F2", $Inv), $LargeStats.CpuPct.ToString("F3", $Inv))
} finally {
    Stop-ActiveLumenProcess -Proc $ActiveProc
    if (Test-Path $TempDir) {
        Remove-Item -Recurse -Force $TempDir -ErrorAction SilentlyContinue
    }
}
