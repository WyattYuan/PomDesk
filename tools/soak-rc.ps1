#Requires -Version 7.0
<#
.SYNOPSIS
    Sample one isolated PomDesk host per stage. No desktop input or screen capture.
.EXAMPLE
    ./tools/soak-rc.ps1 -Stage idle,stress,large
.EXAMPLE
    ./tools/soak-rc.ps1 -Stage long
.EXAMPLE
    ./tools/soak-rc.ps1 -Stage idle,stress,large,long -Items 100 -WarmupSeconds 1 -IdleSeconds 3 -LongSeconds 5 -SampleSeconds 1 -ScrollSeconds 2 -Switches 4 -Selections 4
.DESCRIPTION
    idle: 100 items, 600 s after warmup. stress: 1000 items, 60 s of scrolling,
    100 tab switches, Home/End selections before and after. large: 10000 items,
    launch and alternating Home/End. long: 1000 items, 8 hours after stabilization.
    Items overrides the active item count in every requested stage.

    The script uses the bench-rc hidden hub protocol and the same LabNative
    fixture. Each interaction waits for a single WM_PRINT and GdiFlush, then
    checks the list state. A pass with no Direct2D tiles is retried for up to
    two seconds. The latency includes retries and IPC, excludes physical input
    and DWM. After the last scroll ack, poll for a non-busy catalog every
    10 ms plus paint/IPC time. Keep this wait out of the scroll CPU and latency
    samples. Timings use nearest-rank P95. The stress tabs share the same files,
    alternating normal and compact date-grouped layouts.
    Idle/long measurement reads process counters only, without sending messages.
    Run summaries and incremental samples go to evidence/v1.0.11/soak/<run>.
#>
[CmdletBinding()]
param(
    [ValidateSet('idle','stress','large','long')][string[]]$Stage = @('idle','stress','large'),
    [ValidateNotNullOrEmpty()][string]$BinDir = 'release/v1.0.11',
    [ValidateRange(32,10000)][int]$Items,
    [ValidateRange(1,86400)][int]$IdleSeconds = 600,
    [ValidateRange(1,86400)][int]$LongSeconds = 28800,
    [ValidateRange(1,3600)][int]$SampleSeconds,
    [ValidateRange(-1,3600)][int]$WarmupSeconds = -1,
    [ValidateRange(1,3600)][int]$ScrollSeconds = 60,
    [ValidateRange(1,10000)][int]$Switches = 100,
    [ValidateRange(2,10000)][int]$Selections = 100
)

$ErrorActionPreference = 'Stop'
$root = Split-Path $PSScriptRoot -Parent
$tag = [guid]::NewGuid().ToString('N')
$temp = Join-Path $root "target/soak-$tag"
$output = Join-Path $root "evidence/v1.0.11/soak/$(Get-Date -Format yyyyMMdd-HHmmss)-$($tag.Substring(0,8))"
$exe = Join-Path $temp 'PomDesk.exe'
$defaults = @{
    idle   = @{ count=100;   warm=10;  interval=5 }
    stress = @{ count=1000;  warm=2 }
    large  = @{ count=10000; warm=1 }
    long   = @{ count=1000;  warm=300; interval=60 }
}

function Write-Report {
    $report | ConvertTo-Json -Depth 9 | Set-Content -LiteralPath "$folder/summary.tmp" -Encoding utf8NoBOM
    [IO.File]::Move("$folder/summary.tmp","$folder/summary.json",$true)
}

function Get-Stats([double[]]$Values) {
    $sorted = @($Values | Sort-Object)
    $n = $sorted.Count
    if (!$n) { return }
    [ordered]@{
        count=$n; mean=[math]::Round(($sorted | Measure-Object -Average).Average,3)
        median=($sorted[($n-1) -shr 1]+$sorted[$n -shr 1])/2
        p95=$sorted[[math]::Ceiling(.95*$n)-1]; max=$sorted[-1]
    }
}

function New-Sample {
    $null = [IO.Directory]::CreateDirectory("$profileDir/desktop")
    $source = [IO.Directory]::CreateDirectory("$profileDir/files").FullName
    foreach ($i in 1..$count) {
        $name = 'sample-{0:D5}' -f $i
        if ($i%10 -eq 0) { $null = [IO.Directory]::CreateDirectory("$source/$name") }
        else { [IO.File]::WriteAllText("$source/$name.txt", "Test $i") }
    }
    $tabs = @(@{ title='Files'; content=@{ Folder=$source } })
    if ($kind -eq 'stress') {
        $tabs += @{ title='By date'; content=@{ Folder=$source }; compact=$true; order=@{ by='Modified'; dates=$true } }
    }
    $group = @{
        id=1; folded=$false; active=0; tabs=$tabs
        rect=@{ display=''; x=16; y=16; w=384; h=300 }
    }
    @{ version=1; app=$version; layout=@{ groups=@($group) } } |
        ConvertTo-Json -Depth 10 | Set-Content -LiteralPath "$profileDir/layout.json" -Encoding utf8NoBOM
    '{"hotkey":false,"rules":{"startup":false,"realtime":false}}' |
        Set-Content -LiteralPath "$profileDir/settings.json" -Encoding utf8NoBOM
}

function Assert-Hidden([long]$Handle) {
    if (!$Handle -or $app.HasExited -or [LabNative]::Owner($Handle) -ne $app.Id -or
        [LabNative]::IsWindowVisible($Handle)) { throw "Invalid hidden lab window $Handle" }
}

# WM_SETTINGCHANGE and topology changes can rebind the isolated host.
# Accept only a complete protocol frame from the original coordinator.
function Read-Binding([string]$Line) {
    if ($Line -notmatch '^READY hwnd=(\d+) groups=1 screens=([1-9]\d*) tray=false first_us=(\d+) fence=gdi view=Direct2D renderer=Auto$') {
        throw "Unexpected coordinator response: $Line"
    }
    $handle = [long]$Matches[1]
    $screens = [int]$Matches[2]
    $ready = [long]$Matches[3]
    if ($hub -and $handle -ne $hub) { throw 'Coordinator changed during sampling' }
    $script:hub = $handle
    $monitors = for ($i=0; $i -lt $screens; ++$i) {
        $row = Read-Reply $app
        if ($row -notmatch "^SCREEN index=$i left=-?\d+ top=-?\d+ w=[1-9]\d* h=[1-9]\d* dpi=[1-9]\d*$") {
            throw "Unexpected monitor: $row"
        }
        $row
    }
    $row = Read-Reply $app
    if ($row -notmatch '^PANEL id=1 hwnd=(\d+) left=(-?\d+) top=(-?\d+) w=([1-9]\d*) h=([1-9]\d*) dpi=([1-9]\d*)$') {
        throw "Unexpected lab panel: $row"
    }
    $script:panel = [long]$Matches[1]
    $script:x = [int]$Matches[2]+[int]$Matches[4]/2
    $script:y = [int]$Matches[3]+[int]$Matches[5]/2
    $script:tabY = [int]$Matches[3]+[int]$Matches[6]*45/96
    $geometry = $row -replace ' hwnd=\d+', ''
    if ($report.panel) {
        $report.rebinds += [ordered]@{
            host_elapsed_us=$ready; screens=@($monitors); panel=$geometry
            changed=($geometry -ne $report.panel -or ($monitors -join '|') -ne ($report.screens -join '|'))
        }
    } else {
        $report.screens = @($monitors)
        $report.panel = $geometry
        $report.rebinds = @()
    }
    $ready
}

function Resolve-List {
    Assert-Hidden $hub
    Assert-Hidden $panel
    if ([LabNative]::GetParent($panel) -ne $hub) { throw 'Unexpected lab parent' }
    $script:list = [LabNative]::FindWindowExW($panel,0,'SysListView32','文件')
    Assert-Hidden $list
}

function Start-HostSample {
    $si = [Diagnostics.ProcessStartInfo]::new($exe,"--lab $name")
    $si.WorkingDirectory = $temp
    $si.UseShellExecute = $false
    $si.CreateNoWindow = $true
    $si.WindowStyle = 'Hidden'
    $si.RedirectStandardOutput = $si.RedirectStandardError = $true
    foreach ($key in @($si.Environment.Keys)) {
        if ($key -like 'POMDESK_*') { $null = $si.Environment.Remove($key) }
    }
    $si.Environment['POMDESK_OFFSCREEN'] = '1'
    $timer = [Diagnostics.Stopwatch]::StartNew()
    $script:app = [Diagnostics.Process]::Start($si)
    $line = Read-Reply $app 30000
    $wall = $timer.Elapsed.TotalMilliseconds
    $ready = Read-Binding $line
    $line = Read-Reply $app 60000
    $settled = $timer.Elapsed.TotalMilliseconds
    if ($line -notmatch '^SETTLED elapsed_us=(\d+) icons=(\d+) folders=1$') { throw $line }
    $report.startup = [ordered]@{
        ready_us=$ready; settled_us=[long]$Matches[1]; icons=[int]$Matches[2]
        ready_wall_ms=[math]::Round($wall,3); settled_wall_ms=[math]::Round($settled,3)
    }
    $report.pid = $app.Id
    $report.process_started_utc = $app.StartTime.ToUniversalTime().ToString('o')
    Resolve-List
    $report.initial = Sync-Print
    Assert-List
}

function Stop-HostSample {
    if (!$app) { return }
    try {
        if (!$app.HasExited) {
            if ($hub) { $null = [LabNative]::Send($hub,$app.Id,0x8008,0) }
            if (!$hub -or !$app.WaitForExit(5000)) {
                if (!$app.HasExited) { $app.Kill(); $app.WaitForExit() }
                if ($hub) { throw 'Lab shutdown timed out' }
            }
        }
        $report.exit_code = $app.ExitCode
        if ($app.ExitCode -ne 0 -and $hub) { throw "Lab exited with $($app.ExitCode)" }
    } finally { $app.Dispose(); $script:app = $null }
}

function Read-Paint {
    if (![LabNative]::Send($hub,$app.Id,0x800d,1,-2)) { throw 'Lost lab barrier' }
    if ($null -ne $pending) {
        if (!$pending.Wait(5000)) { throw 'Timeout waiting for lab barrier' }
        $line = $pending.GetAwaiter().GetResult()
        $script:pending = $null
    } else {
        $line = Read-Reply $app 5000
    }
    if ($kind -in 'idle','long') {
        while ($line -like 'READY *') {
            $null = Read-Binding $line
            $line = Read-Reply $app 5000
        }
        Resolve-List
    }
    if ($line -notmatch '^PAINT panel=1 first_us=(\d+) median_us=\d+ p95_us=\d+ draws=(\d+) errors=0 backend=(\w+)$') {
        throw "Single-pass lab paint unavailable: $line"
    }
    $us = [int]$Matches[1]
    $tiles = [int]$Matches[2]
    $backend = $Matches[3]
    $line = Read-Reply $app 5000
    if ($line -notmatch "^SYNC seq=1 boxes=1 icons=(\d+) paths=$count busy=(true|false) renderer=Auto view=Direct2D d2d_draws=(\d+) errors=0$") {
        throw "Catalog or render mismatch: $line"
    }
    [pscustomobject]@{ paint_us=$us; tiles=$tiles; backend=$backend; icons=[int]$Matches[1]; busy=$Matches[2] -eq 'true'; retries=0 }
}

function Sync-Print {
    $start = [Diagnostics.Stopwatch]::StartNew()
    $paint = Read-Paint
    $retries = 0
    while (!$paint.tiles) {
        if ($start.ElapsedMilliseconds -ge 2000) { throw 'No Direct2D tiles after 2 s' }
        [Threading.Thread]::Sleep(2)
        $paint = Read-Paint
        $retries++
    }
    $paint.retries = $retries
    $paint
}

function Assert-List([bool]$Grouped=$false) {
    $n = [LabNative]::ListValue($list,$app.Id,0x1004,0,0)
    if (($Grouped -and $n -le $count) -or (!$Grouped -and $n -ne $count)) {
        throw "Unexpected projected slot count $n for $count entries, grouped=$Grouped"
    }
}

function Wait-Alive([long]$Milliseconds) {
    if ($app.HasExited -or ($Milliseconds -gt 0 -and $app.WaitForExit([int]$Milliseconds))) {
        throw "Lab exited before the phase ended, code $($app.ExitCode)"
    }
}

function Get-Snapshot([string]$Label) {
    $app.Refresh()
    if ($app.HasExited) { throw 'Lab exited during sampling' }
    $sample = [pscustomobject][ordered]@{
        label=$Label; utc=[DateTime]::UtcNow.ToString('o'); elapsed_ms=[math]::Round($clock.Elapsed.TotalMilliseconds,3)
        pid=$app.Id; cpu_ms=$app.TotalProcessorTime.TotalMilliseconds
        private_bytes=$app.PrivateMemorySize64; working_set_bytes=$app.WorkingSet64
        handles=$app.HandleCount; gdi=[LabNative]::GetGuiResources($app.Handle,0)
        user=[LabNative]::GetGuiResources($app.Handle,1)
    }
    if (!$sample.user -or !$sample.gdi) { throw 'GUI counters unavailable' }
    $sample | ConvertTo-Json -Compress | Add-Content -LiteralPath "$folder/samples.jsonl" -Encoding utf8NoBOM
    $sample
}

function Get-Delta($First,$Last) {
    $ms = $Last.elapsed_ms-$First.elapsed_ms
    $cpu = $Last.cpu_ms-$First.cpu_ms
    [ordered]@{
        elapsed_ms=[math]::Round($ms,3); cpu_ms=$cpu; cpu_one_core_percent=[math]::Round(100*$cpu/$ms,6)
        private_bytes=$Last.private_bytes-$First.private_bytes; handles=$Last.handles-$First.handles
        gdi=[int]$Last.gdi-[int]$First.gdi; user=[int]$Last.user-[int]$First.user
    }
}

function Measure-Idle {
    $duration = if ($kind -eq 'idle') { $IdleSeconds } else { $LongSeconds }
    $interval = if ($SampleSeconds) { $SampleSeconds } else { $defaults[$kind].interval }
    $report.duration_seconds = $duration
    $report.interval_seconds = $interval
    $report.baseline = $first = Get-Snapshot baseline
    Write-Report
    $last = $first
    $peak = $first.private_bytes
    $maxGap = 0
    $samples = 1
    # Drain stdout at sample boundaries without waking the idle host.
    $script:pending = $app.StandardOutput.ReadLineAsync()
    $timer = [Diagnostics.Stopwatch]::StartNew()
    do {
        $next = [math]::Min($duration,([math]::Floor($timer.Elapsed.TotalSeconds/$interval)+1)*$interval)
        Wait-Alive ($next*1000-$timer.ElapsedMilliseconds)
        $current = Get-Snapshot $kind
        while ($pending.IsCompleted) {
            $null = Read-Binding $pending.GetAwaiter().GetResult()
            $script:pending = $app.StandardOutput.ReadLineAsync()
        }
        $peak = [math]::Max($peak,$current.private_bytes)
        $maxGap = [math]::Max([double]$maxGap,($current.elapsed_ms-$last.elapsed_ms))
        $last = $current
        $samples++
        $report.latest = $current
        $report.delta = Get-Delta $first $current
        $report.peak_private_bytes = $peak
        $report.sample_count = $samples
        $report.max_gap_ms = [math]::Round($maxGap,3)
        $report.continuous = $maxGap -le ($interval*1500+1000)
        Write-Report
    } while ($last.elapsed_ms-$first.elapsed_ms -lt $duration*1000)
    $report.final = $last
    if ($kind -eq 'idle') {
        $report.full_duration_and_count = $duration -ge 600 -and $count -eq 100
        $report.cpu_within_0_2_percent = $report.delta.cpu_one_core_percent -le 0.2
        $report.peak_private_within_40_mib = $peak -le 40MB
    } else {
        $report.full_duration_and_count = $duration -ge 28800 -and $count -eq 1000
        $report.private_growth_within_5_mib = $report.delta.private_bytes -le 5MB
    }
    $report.after_idle_paint = Sync-Print
    Assert-List
}

function Measure-Actions([string]$Action,[int]$Limit) {
    $rows = [Collections.Generic.List[object]]::new()
    $timer = [Diagnostics.Stopwatch]::StartNew()
    $previous = 0
    $changed = 0
    $wheel = -120
    $offset = [PomDeskLab.SoakScroll]::GetScrollPos($list,1)
    $next = 1000
    $scroll = $Action -eq 'scroll'
    $tabs = $Action -in 'tabs','prime'
    for ($i=0; ($scroll -and $timer.ElapsedMilliseconds -lt 1000*$Limit) -or (!$scroll -and $i -lt $Limit); $i++) {
        $second = $i%2 -eq 0
        $started = $timer.Elapsed.TotalMilliseconds
        if ($scroll) {
            Send-Panel $panel 0x20a $x $y ($wheel -shl 16)
        } elseif ($tabs) {
            Send-Panel $panel 0x20a $x $tabY (-120 -shl 16)
        } else {
            $key = if ($second) { 0x23 } else { 0x24 }
            foreach ($msg in 0x100,0x101) {
                if (![LabNative]::Send($list,$app.Id,$msg,$key)) { throw 'Lost file list' }
            }
        }
        $paint = Sync-Print
        $end = $timer.Elapsed.TotalMilliseconds
        if ($scroll) {
            $position = [PomDeskLab.SoakScroll]::GetScrollPos($list,1)
            if ($position -eq $offset) { $wheel = -$wheel } else { $changed++ }
            $offset = $position
        } elseif ($tabs) {
            Assert-List $second
            $position = [int]$second
        } else {
            $position = [LabNative]::ListValue($list,$app.Id,0x100c,-1,2)
            $expected = if ($second) { $count-1 } else { 0 }
            if ($position -ne $expected) { throw "Selection $position, expected $expected" }
        }
        $rows.Add([pscustomobject][ordered]@{
            step=$i+1; elapsed_ms=[math]::Round($end,3); response_ms=[math]::Round($end-$started,3)
            interval_ms=[math]::Round($end-$previous,3); paint_us=$paint.paint_us
            position=$position; backend=$paint.backend; busy=$paint.busy; icons=$paint.icons
            tiles=$paint.tiles; empty_passes=$paint.retries
        })
        $previous = $end
        if ($scroll -and $end -ge $next) {
            $null = Get-Snapshot scroll
            $next += 1000
        }
        if ($Action -eq 'tabs' -and ($i+1)%10 -eq 0) {
            $tabSamples.Add((Get-Snapshot "tabs-$($i+1)"))
        }
    }
    $elapsed = $timer.Elapsed.TotalMilliseconds
    if ($scroll) {
        $report.scroll_end = Get-Snapshot scroll-end
        # Measure the tail separately so the wait never enters scroll latency.
        $settled = $paint
        while ($settled.busy) {
            if ($timer.Elapsed.TotalMilliseconds - $previous -ge 15000) { throw 'Scroll icons did not settle' }
            Wait-Alive 10
            $settled = Sync-Print
        }
        $tail = if ($paint.busy) { $timer.Elapsed.TotalMilliseconds - $previous } else { 0 }
    }
    $rows | Export-Csv -LiteralPath "$folder/$Action.csv"
    $data = [ordered]@{
        duration_ms=[math]::Round($elapsed,3); count=$rows.Count
        response_ms=Get-Stats $rows.response_ms; paint_us=Get-Stats $rows.paint_us
        backends=@($rows.backend | Sort-Object -Unique)
        initial_empty_count=@($rows | Where-Object { $_.empty_passes -gt 0 }).Count
        empty_passes=($rows.empty_passes | Measure-Object -Sum).Sum
    }
    if ($scroll) {
        if (!$changed) { throw 'No scroll change' }
        $data.changed = $changed
        $data.settle_after_scroll_ms = [math]::Round($tail,3)
        $data.settled_tiles = $settled.tiles
        if ($rows.Count -gt 1) {
            $data.ack_interval_ms = Get-Stats ($rows.interval_ms | Select-Object -Skip 1)
            $data.ack_proxy_within_20_ms = $data.ack_interval_ms.p95 -le 20
        }
        $data.onscreen_interval_ms = $null
    }
    $data
}

function Wait-StableView {
    # A tile rendered while its icon is pending may be evicted by the next
    # asset callback. Measure the same populated viewport at both boundaries.
    $timer = [Diagnostics.Stopwatch]::StartNew()
    Wait-Alive 1000
    do {
        $paint = Sync-Print
        Assert-List
        if (!$paint.busy) { return $paint }
        Wait-Alive 50
    } while ($timer.ElapsedMilliseconds -lt 15000)
    throw 'File view remained busy at the tab measurement boundary'
}

function Measure-Stress {
    $report.before_selection = Measure-Actions before $Selections
    $report.scroll_start = Get-Snapshot scroll-start
    $report.scroll = Measure-Actions scroll $ScrollSeconds
    $report.scroll_delta = Get-Delta $report.scroll_start $report.scroll_end
    $report.prime = Measure-Actions prime 2
    $report.baseline_view = Wait-StableView
    $tabSamples = [Collections.Generic.List[object]]::new()
    $report.baseline = Get-Snapshot tabs-baseline
    $tabSamples.Add($report.baseline)
    $report.tabs = Measure-Actions tabs $Switches
    if ($Switches%2) {
        Send-Panel $panel 0x20a $x $tabY (-120 -shl 16)
        $null = Sync-Print
    }
    $report.final_view = Wait-StableView
    $report.final = Get-Snapshot tabs-end
    $report.delta = Get-Delta $report.baseline $report.final
    $report.gui_within_5 = $report.delta.gdi -le 5 -and $report.delta.user -le 5
    # Look for three consecutive increases in the final ten-switch samples
    # that persist after returning to the initial tab and waiting one second.
    $report.sustained_growth = @(
        foreach ($field in 'gdi','user','handles') {
            $increases = 0
            for ($i=1; $i -lt $tabSamples.Count; $i++) {
                if ($tabSamples[$i].$field -gt $tabSamples[$i-1].$field) { $increases++ } else { $increases=0 }
            }
            if ($increases -ge 3 -and $report.final.$field -ge $tabSamples[-1].$field) { $field }
        }
    )
    $report.after_selection = Measure-Actions after $Selections
    $report.full_duration_and_count = $count -eq 1000 -and $ScrollSeconds -ge 60 -and $Switches -ge 100
    $report.selection_proxy_within_50_ms = $report.before_selection.response_ms.p95 -le 50 -and
        $report.after_selection.response_ms.p95 -le 50
}

function Invoke-Stage([string]$Kind) {
    $count = if ($Items) { $Items } else { $defaults[$kind].count }
    $warm = if ($WarmupSeconds -ge 0) { $WarmupSeconds } else { $defaults[$kind].warm }
    $name = "$kind-$tag"
    $profileDir = Join-Path $temp "lab/$name"
    $folder = [IO.Directory]::CreateDirectory("$output/$kind").FullName
    $report = [ordered]@{
        stage=$kind; items=$count; offscreen=$true; version=$version; exe_sha256=$hash; lab=$name
        started_utc=[DateTime]::UtcNow.ToString('o'); runner_pid=$PID; status='starting'
        warmup_seconds=$warm; fixture='one folder, 10% directories and 90% text files'
    }
    Write-Report
    Write-Host "$kind $count items"
    $script:hub = 0
    $script:pending = $null
    $script:app = $null
    try {
        New-Sample
        try {
            Start-HostSample
            $clock = [Diagnostics.Stopwatch]::StartNew()
            $report.status = 'warming'
            Write-Report
            $null = Get-Snapshot warming
            Wait-Alive ($warm*1000)
            $report.status = 'measuring'
            Write-Report
            switch ($kind) {
                stress { Measure-Stress }
                large {
                    $report.baseline = Get-Snapshot baseline
                    $report.selection = Measure-Actions selection $Selections
                    Assert-List
                    $report.final = Get-Snapshot final
                    $report.delta = Get-Delta $report.baseline $report.final
                    $report.full_count = $count -eq 10000
                }
                default { Measure-Idle }
            }
        } finally { Stop-HostSample }
        $report.status = 'completed'
    } catch {
        $report.status = 'failed'
        $report.error = $_.Exception.Message
        throw
    } finally {
        $report.ended_utc = [DateTime]::UtcNow.ToString('o')
        if (Test-Path -LiteralPath "$folder/samples.jsonl") {
            $report.samples_sha256 = (Get-FileHash -LiteralPath "$folder/samples.jsonl").Hash
        }
        Write-Report
    }
    Write-Output "$folder/summary.json"
}

if (!('PomDeskLab.SoakScroll' -as [type])) {
    Add-Type -Name SoakScroll -Namespace PomDeskLab -MemberDefinition '
        [System.Runtime.InteropServices.DllImport("user32.dll")]
        public static extern int GetScrollPos(System.IntPtr h, int bar);
    '
}
. "$PSScriptRoot/desktop-fixture.ps1"
try {
    $null = [IO.Directory]::CreateDirectory($temp)
    $bin = [IO.Path]::GetFullPath($BinDir,$root)
    Copy-Item -LiteralPath "$bin/PomDesk.exe" -Destination $exe
    $info = (Get-Item -LiteralPath $exe).VersionInfo
    $version = $info.ProductVersion
    if ($info.ProductName -ne 'PomDesk' -or $version -notmatch '^1\.\d+\.\d+') { throw "Invalid PomDesk build in $bin" }
    $hash = (Get-FileHash -LiteralPath $exe).Hash
    Write-Host "Reports: $output"
    foreach ($part in ($Stage.ToLowerInvariant() | Select-Object -Unique)) { Invoke-Stage $part }
} finally {
    $null = [LabNative]::SetThreadDpiAwarenessContext($prev)
    if (Test-Path -LiteralPath $temp) {
        $actual = (Resolve-Path -LiteralPath $temp).ProviderPath
        if ($actual -ne $temp -or (Get-Item -LiteralPath $actual).LinkType) { throw "Unexpected temp path: $actual" }
        Remove-Item -LiteralPath $actual -Recurse -Force
    }
}
