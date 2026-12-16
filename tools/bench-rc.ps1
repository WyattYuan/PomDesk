#Requires -Version 7.0
<#
.SYNOPSIS
    Compare the hidden PomDesk 0.6 D2D and 1.0 renderer paths on identical generated files.
.EXAMPLE
    ./tools/bench-rc.ps1 -Runs 5 -Seconds 12
.EXAMPLE
    ./tools/bench-rc.ps1 -Mode auto -Items 100 -Runs 20 -Seconds 12 -IdleSeconds 600
.EXAMPLE
    ./tools/bench-rc.ps1 -Mode legacy -Runs 1 -Seconds 2
.EXAMPLE
    ./tools/bench-rc.ps1 -BinDir release/qa-v1 -Mode auto -Runs 1 -Seconds 2
.DESCRIPTION
    Seconds applies to each phase. IdleSeconds overrides the idle phase alone.
    The first launch seeds the profile and warms the file cache. READY is the
    host GDI fence. SETTLED includes wallpaper and catalog work. Neither is
    presentation to the screen. Timings use the host clock unless marked wall.

    Every active second includes one 41-pass WM_PRINT batch on the first box
    because hidden lists receive no compositor frames. Gesture latency covers
    the posted event through the host barrier, excluding that batch. When
    comparing 0.6, every mode allows 32 ms for the legacy 16 ms redraw timer
    before printing the scroll midpoint. Use -ScrollSettleMs 32 when repeating
    an individual mode from that comparison. Input deadlines remain unchanged.
    Updates include the filesystem operation, debounce and polling for a settled list.
    Actual timing and counter availability are preserved in the phase JSON.
#>
[CmdletBinding()]
param(
    [ValidateSet('legacy','auto','software','hardware')]
    [string[]]$Mode = @('legacy','auto','software','hardware'),
    [ValidateNotNullOrEmpty()][string]$BinDir = 'release/v1.0.10',
    [ValidateNotNullOrEmpty()][string]$OutputDir = 'evidence/v1.0.10/bench',
    [ValidateSet(100,200)][int]$Items = 200,
    [ValidateRange(0,100)][int]$ScrollSettleMs = ($Mode -contains 'legacy' ? 32 : 0),
    [ValidateRange(1,50)][int]$Runs = 5,
    [ValidateRange(1,300)][int]$Seconds = 12,
    [ValidateRange(1,86400)][int]$IdleSeconds = $Seconds
)

$ErrorActionPreference = 'Stop'
$root = Split-Path $PSScriptRoot -Parent
$tag = [guid]::NewGuid().ToString('N')
$temp = Join-Path $root "target/bench-$tag"
$output = Join-Path ([IO.Path]::GetFullPath($OutputDir,$root)) "$(Get-Date -Format yyyyMMdd-HHmmss)-$($tag.Substring(0,8))"
$sampler = Join-Path $PSScriptRoot 'measure-process.ps1'
$modes = @($Mode.ToLowerInvariant() | Select-Object -Unique)
$counts = $Items -eq 100 ? @(64,16,12,8) : @(128,32,24,16)
$entries = ($counts | Measure-Object -Sum).Sum
$change = Join-Path $temp 'Documents/000-update.txt'
$results = [ordered]@{}
$script:app = $null

function New-Fixture {
    $names = 'Documents','Folders','Images','Notes'
    $groups = for ($i = 0; $i -lt $names.Count; $i++) {
        $folder = [IO.Directory]::CreateDirectory((Join-Path $temp $names[$i])).FullName
        foreach ($n in 1..$counts[$i]) {
            $file = Join-Path $folder ('sample-{0:D3}' -f $n)
            switch ($i) {
                0 { [IO.File]::WriteAllText("$file.txt", "Document $n") }
                1 { $null = [IO.Directory]::CreateDirectory($file) }
                2 {
                    $image = [Drawing.Bitmap]::new(160,100)
                    $dc = [Drawing.Graphics]::FromImage($image)
                    try {
                        $dc.Clear([Drawing.Color]::FromArgb(8*$n,160,255-6*$n))
                        $image.Save("$file.png", [Drawing.Imaging.ImageFormat]::Png)
                    } finally { $dc.Dispose(); $image.Dispose() }
                }
                3 { [IO.File]::WriteAllText("$file.md", "# Note $n") }
            }
        }
        @{
            id = $i+1; folded = $false; active = 0
            rect = @{ display=''; x=16+496*($i%2); y=16+320*($i -shr 1); w=384; h=256 }
            tabs = @(@{title=$names[$i]; content=@{Folder=$folder}})
        }
    }
    foreach ($case in $modes) {
        $legacy = $case -eq 'legacy'
        $package = if ($legacy) { "$root/release/v0.6" } else { [IO.Path]::GetFullPath($BinDir,$root) }
        $bin = Join-Path $temp $case
        $profileDir = [IO.Directory]::CreateDirectory("$bin/lab/$tag").FullName
        $null = [IO.Directory]::CreateDirectory("$profileDir/desktop")
        $exe = Join-Path $bin 'PomDesk.exe'
        Copy-Item -LiteralPath "$package/PomDesk.exe" -Destination $exe
        $info = (Get-Item -LiteralPath $exe).VersionInfo
        $version = $info.ProductVersion
        if ($info.ProductName -ne 'PomDesk' -or ($legacy -and $version -ne '0.6.0') -or
            (!$legacy -and $version -notmatch '^1\.\d+\.\d+')) {
            throw "Unexpected PomDesk build for $case in $package"
        }
        $layout = @{version=1; layout=@{groups=$groups}}
        if (!$legacy) { $layout.app = $version }
        $layout | ConvertTo-Json -Depth 10 | Set-Content -LiteralPath "$profileDir/layout.json" -Encoding utf8NoBOM
        '{"snap":false,"hotkey":false,"rules":{"startup":false,"realtime":false}}' |
            Set-Content -LiteralPath "$profileDir/settings.json" -Encoding utf8NoBOM
        $null = [IO.Directory]::CreateDirectory("$output/$case")
        $results[$case] = [ordered]@{
            version=$version; sha256=(Get-FileHash -LiteralPath $exe).Hash
            startup=@(); phases=[ordered]@{}
        }
        if (!$legacy) {
            if ($rcHash -and $results[$case].sha256 -ne $rcHash) { throw 'The RC package changed during setup' }
            $rcHash = $results[$case].sha256
        }
    }
}

function Assert-Hidden([long]$Handle) {
    if (!$Handle -or $app.HasExited -or [LabNative]::Owner($Handle) -ne $app.Id -or
        [LabNative]::IsWindowVisible($Handle)) { throw "Expected hidden lab window $Handle owned by PID $($app.Id)" }
}

function Sync-Lab([int]$Paint = 0) {
    $seq = if ($Paint) { $Paint } else { 0 }
    $action = if ($Paint) { -1 } else { 0 }
    if (![LabNative]::Send($hub,$app.Id,0x800d,$seq,$action)) { throw 'Lab barrier failed' }
    $draw = $null
    if ($Paint) {
        $line = Read-Reply $app
        if ($line -notmatch "^PAINT panel=$Paint first_us=(\d+) median_us=(\d+) p95_us=(\d+) draws=(\d+) errors=0(?: backend=(\w+))?$" -or [int]$Matches[4] -lt 41) {
            throw "Paint failed: $line"
        }
        $draw = [ordered]@{
            panel=$Paint; first_us=[int]$Matches[1]; median_us=[int]$Matches[2]
            p95_us=[int]$Matches[3]; draws=[int]$Matches[4]
            backend=if ($Matches[5]) { $Matches[5] } else { 'legacy-d2d' }
        }
    }
    $line = Read-Reply $app
    if ($line -notmatch "^SYNC seq=$seq boxes=4 icons=\d+ paths=(\d+) busy=(true|false) (?:renderer=\w+ )?view=Direct2D d2d_draws=(\d+) errors=0$") {
        throw "Bad barrier: $line"
    }
    [pscustomobject]@{ paths=[int]$Matches[1]; busy=$Matches[2] -eq 'true'; draws=[long]$Matches[3]; paint=$draw }
}

function Start-Bench([string]$Case) {
    $script:hub = 0
    $bin = Join-Path $temp $Case
    $si = [Diagnostics.ProcessStartInfo]::new("$bin/PomDesk.exe")
    $si.WorkingDirectory = $bin
    $si.UseShellExecute = $false
    $si.CreateNoWindow = $true
    $si.WindowStyle = 'Hidden'
    $si.RedirectStandardOutput = $si.RedirectStandardError = $true
    foreach ($key in @($si.Environment.Keys)) {
        if ($key -like 'POMDESK_*') { $null = $si.Environment.Remove($key) }
    }
    $si.Environment['POMDESK_OFFSCREEN'] = '1'
    $si.Arguments = "--lab $tag"
    if ($Case -eq 'legacy') { $si.Arguments += ' --view d2d' }
    elseif ($Case -ne 'auto') { $si.Arguments += " --renderer $Case" }

    $timer = [Diagnostics.Stopwatch]::StartNew()
    $script:app = [Diagnostics.Process]::Start($si)
    $ready = Read-Reply $app
    $first = $timer.Elapsed.TotalMilliseconds
    if ($ready -notmatch '^READY hwnd=(\d+) groups=4 screens=(\d+) tray=false first_us=(\d+) fence=gdi view=Direct2D(?: renderer=(\w+))?$') {
        throw "Unexpected lab header: $ready"
    }
    $script:hub = [long]$Matches[1]
    $monitors = [int]$Matches[2]
    $firstUs = [long]$Matches[3]
    if ($Case -ne 'legacy' -and $Case -ne $Matches[4]) { throw "Renderer mismatch: $ready" }
    $screens = foreach ($n in 1..$monitors) { Read-Reply $app }
    $panels = foreach ($n in 1..4) { Read-Reply $app }
    $done = Read-Reply $app 30000
    $loaded = $timer.Elapsed.TotalMilliseconds
    if ($done -notmatch '^SETTLED elapsed_us=(\d+) icons=(\d+) folders=(\d+)$') { throw "Unexpected settle: $done" }
    $launch = [ordered]@{
        pid=$app.Id; ready_us=$firstUs; settled_us=[long]$Matches[1]
        ready_wall_ms=[math]::Round($first,3); settled_wall_ms=[math]::Round($loaded,3)
        icons=[int]$Matches[2]; folders=[int]$Matches[3]; screens=@($screens)
    }
    Assert-Hidden $hub
    $script:boxes = @{}
    foreach ($line in $panels) {
        if ($line -notmatch '^PANEL id=([1-4]) hwnd=(\d+) left=(-?\d+) top=(-?\d+) w=(\d+) h=(\d+) dpi=(\d+)$') { throw $line }
        $id = [int]$Matches[1]
        $h = [long]$Matches[2]
        Assert-Hidden $h
        if ([LabNative]::GetParent($h) -ne $hub) { throw 'Panel is not a child of the lab hub' }
        $list = [LabNative]::FindWindowExW($h,0,'SysListView32','文件')
        Assert-Hidden $list
        if ([LabNative]::ListValue($list,$app.Id,0x1004,0,0) -ne $counts[$id-1]) { throw "Unexpected list size in panel $id" }
        $boxes[$id] = @{ handle=$h; list=$list; scale=([int]$Matches[7]/96) }
    }
    $launch.panels = @($panels -replace ' hwnd=\d+', '')
    $state = Sync-Lab
    if ($boxes.Count -ne 4 -or $state.busy -or $state.paths -ne $entries) { throw "Wrong fixture: $state" }
    $launch
}

function Stop-Bench {
    if (!$app) { return }
    try {
        if (!$app.HasExited) {
            if ($hub) { $null = [LabNative]::Send($hub,$app.Id,0x8008,0) }
            if (!$hub -or !$app.WaitForExit(5000)) {
                if (!$app.HasExited) { $app.Kill(); $app.WaitForExit() }
                if ($hub) { throw 'Lab shutdown timed out' }
            }
        }
        if ($app.ExitCode -ne 0 -and $hub) { throw "Lab failed: $($app.StandardError.ReadToEnd())" }
    } finally { $app.Dispose(); $script:app = $null }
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

function Wait-Deadline([int]$Offset) {
    $wait = $Offset - $clock.ElapsedMilliseconds
    if ($wait -gt 0) { Start-Sleep -Milliseconds $wait }
}

function Invoke-Update([bool]$Add) {
    $expected = $counts[0]+[int]$Add
    $tick = [Diagnostics.Stopwatch]::StartNew()
    if ($Add) { [IO.File]::WriteAllText($change,'new') } else { [IO.File]::Delete($change) }
    do {
        Start-Sleep -Milliseconds 20
        $state = Sync-Lab
        if (!$state.busy -and $state.paths -eq $entries+[int]$Add -and
            [LabNative]::ListValue($boxes[1].list,$app.Id,0x1004,0,0) -eq $expected) {
            return [math]::Round($tick.Elapsed.TotalMilliseconds,3)
        }
    } while ($tick.ElapsedMilliseconds -lt 6000)
    throw "Folder change not reflected: $state"
}

function Invoke-Cycle([string]$Phase,[int]$Second) {
    $offset = 1000*$Second
    Wait-Deadline ($offset+50)
    $sample = [ordered]@{ start_ms=$clock.ElapsedMilliseconds; latency_ms=@() }
    $box = $boxes[1]
    $h = $box.handle
    Assert-Hidden $h
    Assert-Hidden $box.list
    if ($Phase -eq 'update') {
        $sample.add = ($Second % 2 -eq 0)
        $sample.latency_ms += Invoke-Update $sample.add
        $sample.paint = (Sync-Lab 1).paint
    } else {
        $rect = Get-FrameRect $h
        $w = $rect.r-$rect.l
        $height = $rect.b-$rect.t
        if ($Phase -eq 'scroll') {
            $y0 = [PomDeskLab.BenchScroll]::GetScrollPos($box.list,1)
        } else {
            $x = if ($Phase -eq 'move') { [int]($w/2) } else { $w-2 }
            $y = if ($Phase -eq 'move') { [int](15*$box.scale) } else { $height-2 }
            Send-Panel $h 0x201 $x $y 1
            $null = Sync-Lab
        }
        $now = $rect
        foreach ($step in 1..16) {
            Wait-Deadline ($offset+50*$step)
            $distance = [int]((8-[math]::Abs(8-$step))*8*$box.scale)
            $tick = [Diagnostics.Stopwatch]::StartNew()
            if ($Phase -eq 'scroll') {
                $delta = if ($step -le 8) { -120 } else { 120 }
                Send-Panel $h 0x20a ($rect.l+$w/2) ($rect.t+$height/2) ($delta -shl 16)
            } elseif ($Phase -eq 'move') {
                Send-Panel $h 0x200 ($x+$distance+$rect.l-$now.l) $y 1
            } else {
                Send-Panel $h 0x200 ($x+$distance) ($y+$distance/2) 1
            }
            $null = Sync-Lab
            $sample.latency_ms += [math]::Round($tick.Elapsed.TotalMilliseconds,3)
            $now = Get-FrameRect $h
            if ($step -eq 8) {
                $sample.delta_px = switch ($Phase) {
                    scroll { [PomDeskLab.BenchScroll]::GetScrollPos($box.list,1)-$y0 }
                    move { $now.l-$rect.l }
                    resize { $now.r-$rect.r }
                }
                if ($sample.delta_px -le 0 -or ($Phase -ne 'scroll' -and
                    [math]::Abs($sample.delta_px-$distance) -gt 2) -or
                    ($Phase -eq 'resize' -and [math]::Abs($now.b-$rect.b-$distance/2) -gt 2)) {
                    throw "$Phase did not reach the expected position"
                }
                if ($Phase -eq 'scroll') {
                    # LVN_ENDSCROLL queues a file-view refresh behind the input
                    # barrier. Drain it outside the timed gesture, before WM_PRINT.
                    $null = Sync-Lab
                    if ($scrollSettleMs) { [Threading.Thread]::Sleep($scrollSettleMs) }
                }
                $sample.paint = (Sync-Lab 1).paint
            }
        }
        if ($Phase -eq 'scroll') {
            if ([PomDeskLab.BenchScroll]::GetScrollPos($box.list,1) -ne $y0) { throw 'Scroll did not return to origin' }
        } else {
            Send-Panel $h 0x202 $x $y
            $null = Sync-Lab
            $end = Get-FrameRect $h
            foreach ($field in 'l','t','r','b') {
                if ([math]::Abs($end.$field-$rect.$field) -gt 2) { throw "$Phase did not return to origin" }
            }
        }
    }
    $sample.end_ms = $clock.ElapsedMilliseconds
    $sample
}

function Measure-Phase([string]$Case,[string]$Phase) {
    $duration = if ($Phase -eq 'idle') { $IdleSeconds } else { $Seconds }
    Write-Host "$Case $Phase ($duration s)"
    $file = "$output/$Case/$Phase.json"
    $cycles = @()
    if ($Phase -eq 'idle') {
        & $sampler -ProcessId $app.Id -Seconds $duration -OutputFile $file
    } else {
        $worker = [PowerShell]::Create()
        $gate = [Threading.ManualResetEventSlim]::new()
        try {
            $null = $worker.AddScript({
                param($signal,$path,$processId,$duration,$out)
                $signal.Set()
                & $path -ProcessId $processId -Seconds $duration -OutputFile $out
            }).AddArgument($gate).AddArgument($sampler).AddArgument($app.Id).AddArgument($duration).AddArgument($file)
            $pending = $worker.BeginInvoke()
            if (!$gate.Wait(5000)) { throw 'Sampler failed to start' }
            $started = [DateTime]::UtcNow
            $clock = [Diagnostics.Stopwatch]::StartNew()
            $cycles = @(for ($s=0; $s -lt $duration; $s++) { Invoke-Cycle $Phase $s })
            $null = $worker.EndInvoke($pending)
            if ($worker.HadErrors) { throw $worker.Streams.Error[0] }
        } finally { $worker.Dispose(); $gate.Dispose() }
        ConvertTo-Json -InputObject $cycles -Depth 6 | Set-Content -LiteralPath "$output/$Case/$Phase-events.json"
    }
    $raw = Get-Content -Raw -LiteralPath $file | ConvertFrom-Json
    if ($raw.status -ne 'completed' -or $raw.process_id -ne $app.Id) { throw 'Incomplete sampler report' }
    $stats = $raw.summary
    $stats | Add-Member NoteProperty issues $raw.issues
    $stats | Add-Member NoteProperty logical_processors $raw.logical_processors
    $stats | Add-Member NoteProperty sample_count $raw.sample_count
    if ($cycles.Count) {
        $zero = ($started-([datetime]$raw.started_utc).ToUniversalTime()).TotalMilliseconds-$raw.samples[0].elapsed_ms
        $stats | Add-Member NoteProperty latency_ms (Get-Stats ($cycles | ForEach-Object { $_.latency_ms }))
        $stats | Add-Member NoteProperty paint_median_us (Get-Stats ($cycles | ForEach-Object { $_.paint.median_us }))
        $backend = @($cycles | ForEach-Object { $_.paint.backend } | Sort-Object -Unique)
        $stats | Add-Member NoteProperty backends $backend
        $stats | Add-Member NoteProperty first_event_ms ([math]::Round($zero+$cycles[0].start_ms,3))
        $stats | Add-Member NoteProperty last_event_ms ([math]::Round($zero+$cycles[-1].end_ms,3))
        $covered = $stats.first_event_ms -ge 0 -and $stats.last_event_ms -le $stats.elapsed_ms
        $stats | Add-Member NoteProperty full_coverage $covered
        if (!$covered) { Write-Warning "$Case $Phase workload exceeded counter window" }
    }
    $stats
}

if (!('PomDeskLab.BenchScroll' -as [type])) {
    Add-Type -Name BenchScroll -Namespace PomDeskLab -MemberDefinition '
        [System.Runtime.InteropServices.DllImport("user32.dll")]
        public static extern int GetScrollPos(System.IntPtr h, int bar);
    '
}
. "$PSScriptRoot/desktop-fixture.ps1"
try {
    New-Fixture
    Write-Host "Reports: $output"
    for ($round=0; $round -le $Runs; $round++) {
        for ($j=0; $j -lt $modes.Count; $j++) {
            $case = $modes[($j+$round)%$modes.Count]
            $result = $results[$case]
            try {
                $launch = Start-Bench $case
                if (!$round) { $result.warmup=$launch; continue }
                Write-Host "$case $round/$Runs ready=$($launch.ready_us)us settled=$($launch.settled_us)us"
                $result.startup += $launch
            } finally { Stop-Bench }
        }
    }
    foreach ($case in $modes) {
        $result = $results[$case]
        $result.ready_us = Get-Stats ($result.startup | ForEach-Object { $_.ready_us })
        $result.ready_wall_ms = Get-Stats ($result.startup | ForEach-Object { $_.ready_wall_ms })
        $result.settled_wall_ms = Get-Stats ($result.startup | ForEach-Object { $_.settled_wall_ms })
        $result.settled_us = Get-Stats ($result.startup | ForEach-Object { $_.settled_us })
        $result | ConvertTo-Json -Depth 12 | Set-Content -LiteralPath "$output/$case/startup.json"
    }
    foreach ($case in $modes) {
        $result = $results[$case]
        try {
            $result.load_launch = Start-Bench $case
            $result.paint = @(foreach ($id in 1..4) { (Sync-Lab $id).paint })
            $result.backends = @($result.paint.backend | Sort-Object -Unique)
            if ($case -in 'hardware','software' -and ($result.backends.Count -ne 1 -or $result.backends[0] -ne $case)) {
                Write-Warning "Requested $case but observed $($result.backends -join ', ')"
            }
            Start-Sleep -Milliseconds 1000
            foreach ($phase in 'idle','scroll','move','resize','update') {
                $result.phases[$phase] = Measure-Phase $case $phase
            }
            if ([IO.File]::Exists($change)) { $null = Invoke-Update $false }
        } finally { Stop-Bench }
        $result | ConvertTo-Json -Depth 12 | Set-Content -LiteralPath "$output/$case/result.json"
    }
    $report = [ordered]@{
        offscreen=$true; seconds_per_phase=$Seconds; idle_seconds=$IdleSeconds; runs=$Runs; items_per_box=$counts
        event_steps_per_second=16; print_passes_per_active_second=41; update_poll_ms=20
        scroll_settle_ms=$scrollSettleMs
        results=$results
    }
    $report | ConvertTo-Json -Depth 12 | Set-Content -LiteralPath "$output/summary.json"
    Write-Output "$output/summary.json"
} finally {
    $null = [LabNative]::SetThreadDpiAwarenessContext($prev)
    if (Test-Path -LiteralPath $temp) {
        $actual = (Resolve-Path -LiteralPath $temp).ProviderPath
        if ($actual -ne $temp -or (Get-Item -LiteralPath $actual).LinkType) { throw "Unexpected temp path: $actual" }
        Remove-Item -LiteralPath $actual -Recurse -Force
    }
}
