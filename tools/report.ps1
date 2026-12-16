#Requires -Version 7.0
param([string]$Dir = (Join-Path $PSScriptRoot '../evidence/v0.1'))
$ErrorActionPreference = 'Stop'

function Get-MetricSummary([string]$metric, [double[]]$numbers, [int]$expected) {
    $sorted = @($numbers | Sort-Object)
    $n = $sorted.Count
    if ($n -ne $expected) { throw "Expected $expected samples for $metric, got $n" }
    $midpoint = ($sorted[[math]::Floor($n/2)] + $sorted[[math]::Floor(($n-1)/2)]) / 2
    [pscustomobject]@{
        metric = $metric
        N = $n
        min = $sorted[0]
        median = [math]::Round($midpoint, 3)
        p95 = $sorted[[math]::Ceiling($n*0.95)-1]
        max = $sorted[-1]
    }
}

$starts = @(Import-Csv "$Dir/startup.csv" | Select-Object -Skip 1)
$timings = Import-Csv "$Dir/timings.csv"
$idle = Import-Csv "$Dir/idle.csv"
$summary = @(
    Get-MetricSummary 'first_ms' $starts.first_ms 7
    Get-MetricSummary 'settled_ms' $starts.settled_ms 7
    foreach ($action in 'barrier','tab','drag') {
        $samples = @($timings | Where-Object action -eq $action)
        $expected = if ($action -eq 'barrier') { 21 } else { 40 }
        Get-MetricSummary "$($action)_ms" $samples.ms $expected
    }
    Get-MetricSummary 'ws_MiB' ($idle.ws | ForEach-Object { [math]::Round([long]$_/1MB, 2) }) 7
    Get-MetricSummary 'private_MiB' ($idle.private | ForEach-Object { [math]::Round([long]$_/1MB, 2) }) 7
)
$summary | Export-Csv "$Dir/summary.csv"
$summary | Format-Table
$ms = [double]$idle[-1].ms - $idle[0].ms
$cpu = [double]$idle[-1].cpu_ms - $idle[0].cpu_ms
$cycles = [long]$idle[-1].cycles - $idle[0].cycles
"Idle_ms=$ms cpu_ms=$cpu one_core_pct=$([math]::Round($cpu/$ms*100,4)) cycles=$cycles gdi=$($idle[-1].gdi)"
