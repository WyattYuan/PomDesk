#Requires -Version 7.0
<#
.SYNOPSIS
    Sample one running Windows process without changing its workload.
.EXAMPLE
    ./tools/measure-process.ps1 -ProcessId 1234 -Seconds 12 -OutputFile evidence/idle.json
.DESCRIPTION
    Start this after the application settles for an idle run. For a load run, keep
    the workload active throughout the recorded interval. The first sample is a
    baseline. Absolute one-second deadlines avoid accumulating query latency.
    CPU percent uses all logical processors available to the sampler. GPU engine
    percentages are summed across engines and adapters, so they may exceed 100.
    Memory means use valid snapshots. Raw GPU means weight valid intervals by
    duration. Formatted GPU values are integer snapshots when raw CIM is absent.
    A null metric has no valid observation. See issues, count and per-sample status.
#>
[CmdletBinding()]
param(
    [Parameter(Mandatory)][ValidateRange(1, 2147483647)][int]$ProcessId,
    [ValidateRange(1, 86400)][int]$Seconds = 12,
    [Parameter(Mandatory)][ValidateNotNullOrEmpty()][string]$OutputFile
)

$ErrorActionPreference = 'Stop'
$outputPath = $ExecutionContext.SessionState.Path.GetUnresolvedProviderPathFromPSPath($OutputFile)
$null = [IO.Directory]::CreateDirectory([IO.Path]::GetDirectoryName($outputPath))
$logical = [Environment]::ProcessorCount
$issues = [Collections.Generic.HashSet[string]]::new()
$sources = @{ GPUProcessMemory = $null; GPUEngine = $null }
$queryStatus = @{}
$samples = [Collections.Generic.List[object]]::new()

function Read-GpuInstances([string]$Kind) {
    # CIM class/property names are locale independent. WQL '_' is a wildcard
    # unless escaped. Constrain the provider query itself to the PID, including
    # the trailing separator so e.g. pid_12 never matches pid_123.
    if ($sources[$Kind] -eq 'unavailable') { return }
    $modes = if ($sources[$Kind]) { $sources[$Kind] } else { 'Raw', 'Formatted' }
    foreach ($mode in $modes) {
        $class = "Win32_Perf${mode}Data_GPUPerformanceCounters_$Kind"
        $query = "SELECT * FROM $class WHERE Name LIKE 'pid[_]${ProcessId}[_]%'"
        try {
            $rows = @(Get-CimInstance -Query $query -OperationTimeoutSec 3 -ErrorAction Stop)
            $sources[$Kind] = $mode
            $queryStatus[$Kind] = if ($rows.Count) { 'ok' } else { 'no_instances' }
            foreach ($row in $rows) {
                if ($row.Name -like "pid_${ProcessId}_*") { $row }
            }
            return
        } catch {
            $reason = $_.Exception.NativeErrorCode
            if (!$reason) { $reason = $_.Exception.GetType().Name }
            $null = $issues.Add("${class}:$reason")
        }
    }
    $queryStatus[$Kind] = 'query_failed'
    if (!$sources[$Kind]) {
        $sources[$Kind] = 'unavailable'
        $queryStatus[$Kind] = 'unavailable'
    }
}

function Get-InstanceTotal([array]$Rows, [string]$Field) {
    if (!$Rows.Count) { return $null }
    $total = 0L
    foreach ($row in $Rows) {
        if ($null -eq $row.$Field) {
            $null = $issues.Add("missing_counter:$Field")
            return $null
        }
        $total += $row.$Field
    }
    return $total
}

function Get-Summary([string]$Field) {
    $values = @($samples | ForEach-Object { if ($null -ne $_.$Field) { $_.$Field } })
    $stats = $values | Measure-Object -Average -Maximum
    $mean = $stats.Average
    if ($Field -eq 'gpu_engine_percent' -and $sources.GPUEngine -eq 'Raw' -and $values.Count) {
        $weighted = 0.0
        $duration = 0.0
        foreach ($point in $samples) {
            if ($point.gpu_engine_status -ne 'ok') { continue }
            $duration += $point.gpu_interval_ms
            $weighted += $point.gpu_interval_ms * $point.gpu_engine_percent
        }
        $mean = $weighted / $duration
    }
    [ordered]@{
        count = $values.Count
        mean = if ($values.Count) { [math]::Round($mean, 6) }
        peak = $stats.Maximum
        last = if ($samples.Count) { $samples[-1].$Field }
    }
}

$process = [Diagnostics.Process]::GetProcessById($ProcessId)
$previous = @{}
$status = 'completed'
$started = [DateTime]::UtcNow
$clock = [Diagnostics.Stopwatch]::StartNew()
try {
    for ($slot = 0; $slot -le $Seconds; $slot++) {
        $wait = 1000 * $slot - $clock.ElapsedMilliseconds
        if ($wait -gt 0) { Start-Sleep -Milliseconds $wait }
        $process.Refresh()
        if ($process.HasExited) { $status = 'exited'; break }
        try {
            $cpu = $process.TotalProcessorTime.TotalMilliseconds
            $elapsed = $clock.Elapsed.TotalMilliseconds
            $privateBytes = $process.PrivateMemorySize64
            $workingSet = $process.WorkingSet64
        } catch {
            if ($process.HasExited) { $status = 'exited'; break }
            throw
        }
        $memory = @(Read-GpuInstances GPUProcessMemory)
        $engines = @(Read-GpuInstances GPUEngine)
        if ($process.HasExited) { $status = 'exited'; break }

        $current = @{}
        $engineStatus = $queryStatus.GPUEngine
        $interval = $null
        $sum = 0.0
        $details = foreach ($engine in $engines) {
            $key = $engine.Name
            $current[$key] = $engine
            $usage = $engine.UtilizationPercentage
            $percent = $null
            if ($null -eq $usage) {
                $engineStatus = 'missing_utilization'
            } elseif ($sources.GPUEngine -eq 'Formatted') {
                $percent = [double]$usage
            } elseif ($null -eq $engine.Timestamp_Sys100NS) {
                $engineStatus = 'missing_timestamp'
            } elseif (!$previous.ContainsKey($key)) {
                $engineStatus = if ($slot -eq 0) { 'baseline' } else { 'instances_changed' }
            } else {
                # PERF_100NSEC_TIMER stores cumulative busy time. Subtract as
                # signed integers before converting the delta to a percentage.
                $prior = $previous[$key]
                $duration = [long]$engine.Timestamp_Sys100NS - [long]$prior.Timestamp_Sys100NS
                $busy = [long]$usage - [long]$prior.UtilizationPercentage
                if ($duration -le 0 -or $busy -lt 0 -or $null -eq $prior.UtilizationPercentage -or $null -eq $prior.Timestamp_Sys100NS) {
                    $engineStatus = 'invalid_delta'
                } else {
                    $percent = 100.0 * $busy / $duration
                    $interval = $duration / 10000.0
                }
            }
            if ($null -ne $percent) { $sum += $percent }
            [ordered]@{ name = $key; percent = if ($null -ne $percent) { [math]::Round($percent, 6) } }
        }
        if ($engines.Count -and $sources.GPUEngine -eq 'Raw' -and $current.Count -lt $previous.Count) {
            $engineStatus = 'instances_changed'
        }
        $previous = $current
        if ($engineStatus -notin 'ok', 'baseline') { $null = $issues.Add("GPUEngine:$engineStatus") }
        if (!$memory.Count) { $null = $issues.Add("GPUProcessMemory:$($queryStatus.GPUProcessMemory)") }
        $samples.Add([pscustomobject][ordered]@{
            elapsed_ms = [math]::Round($elapsed, 3)
            query_ms = [math]::Round($clock.Elapsed.TotalMilliseconds - $elapsed, 3)
            cpu_ms = $cpu
            private_bytes = $privateBytes
            working_set_bytes = $workingSet
            gpu_dedicated_bytes = Get-InstanceTotal $memory DedicatedUsage
            gpu_shared_bytes = Get-InstanceTotal $memory SharedUsage
            gpu_committed_bytes = Get-InstanceTotal $memory TotalCommitted
            gpu_memory_status = $queryStatus.GPUProcessMemory
            gpu_engine_percent = if ($engineStatus -eq 'ok') { [math]::Round($sum, 6) }
            gpu_interval_ms = if ($engineStatus -eq 'ok') { $interval }
            gpu_engine_status = $engineStatus
            gpu_memory = @($memory | Select-Object Name, DedicatedUsage, SharedUsage, TotalCommitted)
            gpu_engines = @($details)
        })
        if ($slot -lt $Seconds) {
            $slot = [math]::Min($Seconds - 1, [math]::Max($slot, [int][math]::Floor($clock.Elapsed.TotalSeconds) - 1))
        }
    }
} finally {
    $process.Dispose()
}

$summary = [ordered]@{ elapsed_ms = 0; cpu_ms = $null; cpu_percent = $null; cpu_one_core_percent = $null }
if ($samples.Count -ge 2) {
    $summary.elapsed_ms = [math]::Round($samples[-1].elapsed_ms - $samples[0].elapsed_ms, 3)
    $summary.cpu_ms = $samples[-1].cpu_ms - $samples[0].cpu_ms
    $oneCore = 100.0 * $summary.cpu_ms / $summary.elapsed_ms
    $summary.cpu_one_core_percent = [math]::Round($oneCore, 6)
    $summary.cpu_percent = [math]::Round($oneCore / $logical, 6)
}
foreach ($field in 'private_bytes','working_set_bytes','gpu_dedicated_bytes','gpu_shared_bytes','gpu_committed_bytes','gpu_engine_percent') {
    $summary[$field] = Get-Summary $field
}
$report = [ordered]@{
    process_id = $ProcessId
    started_utc = $started.ToString('o')
    status = $status
    requested_seconds = $Seconds
    interval_ms = 1000
    sample_count = $samples.Count
    logical_processors = $logical
    cim_sources = $sources
    issues = @($issues)
    summary = $summary
    samples = $samples
}
$report | ConvertTo-Json -Depth 6 | Set-Content -LiteralPath $outputPath -Encoding utf8
