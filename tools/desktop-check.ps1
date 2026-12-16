$sourceTool = Join-Path $root 'target/v0.2/release/examples/send_drop.exe'
if (!(Test-Path -LiteralPath $sourceTool)) { throw 'Build the sample source using -WithDriver' }
$panel = $panels[2]
$r = Get-FrameRect $panel
$w = $r.r - $r.l
$unit = $screens[0].dpi / 96
$layout = Read-Layout
$initial = @($layout.groups[1].tabs[3].content.Links)
if ($initial.Count -lt 4 -or !$layout.groups[0].tabs[0].content.Folder) {
    throw 'Use the four-box workspace fixture with at least four desktop shortcuts'
}
$x = [int]($w / 20)
$y = [int](92 * $unit)
$beforePoint = [LabNative]::Pack(($r.l+$x),($r.t+$y))
$oldWindow = [LabNative]::GetForegroundWindow()
$oldPid = [LabNative]::Owner($oldWindow)
$toggle = !(Test-PanelHit $panel ([LabNative]::WindowFromPoint($beforePoint)))
if ($ShowDesktop -and $screens.Count -gt 1) {
    $secondary = $screens[1]
    $underSecondary = [LabNative]::WindowFromPoint([LabNative]::Pack(($secondary.x+320),($secondary.y+120)))
    $toggle = $toggle -or ![LabNative]::IsDesktopSurface($underSecondary)
}
Record-Event "covered=$toggle idle_ms=$([LabNative]::IdleMs())"
if ($toggle -and !$ShowDesktop) { throw 'Desktop covered. Use -ShowDesktop only when the session is idle.' }
if ((Get-Process LogonUI -ErrorAction SilentlyContinue | Where-Object SessionId -eq $app.SessionId) -or
    [LabNative]::HasHeldKey() -or [LabNative]::IdleMs() -lt 25000) { throw 'Busy or locked session. Desktop left alone.' }

if ($toggle) { [LabNative]::WinD() }
try {
    Start-Sleep -Milliseconds 550
    Record-Event "WinD=$toggle foreground_is_shell=$([LabNative]::Owner([LabNative]::GetForegroundWindow()) -eq [LabNative]::ShellPid())"
    foreach ($id in 1..4) {
        $bounds = Get-FrameRect $panels[$id]
        $center = [LabNative]::Pack((($bounds.l+$bounds.r)/2),(($bounds.t+$bounds.b)/2))
        Test-That (Test-PanelHit $panels[$id] ([LabNative]::WindowFromPoint($center))) "box $id visible and hit"
    }
    Save-Panel $panels[1] 'live-active' -Visible
    Save-Panel $panel 'live-shortcuts' -Visible
    Save-Panel $panels[3] 'live-workspace' -Visible
    Save-Panel $panels[4] 'live-pictures' -Visible
    $source = $initial[0]
    Invoke-PanelDrag $panel $x $y ([int]($w*0.285)) $y
    Wait-Layout {param($s) $s.groups[1].tabs[3].content.Links[2] -eq $source} 'manual reorder in shortcuts' 1200
    Invoke-PanelDrag $panel ([int]($w*0.25)) $y ([int]($w*2.5/6)) ([int](45*$unit))
    Wait-Layout {param($s) $s.groups[1].active -eq 2 -and
        $s.groups[1].tabs[2].content.Links[0] -eq $source -and
        $s.groups[1].tabs[3].content.Links.Count -eq $initial.Count-1} 'move reference to another tab' 1200

    $sample = Join-Path $profileDir '样例-拖放.txt'
    "PomDesk test $(Get-Date -Format o)" | Set-Content -LiteralPath $sample -Encoding utf8
    function Read-SampleState {
        $item = Get-Item -LiteralPath $sample -Force
        $digest = (Get-FileHash -LiteralPath $sample).Hash
        "attributes=$([int]$item.Attributes) bytes=$($item.Length) created=$($item.CreationTimeUtc.Ticks) modified=$($item.LastWriteTimeUtc.Ticks) sha256=$digest"
    }
    [IO.File]::SetAttributes($sample, [IO.File]::GetAttributes($sample) -bor [IO.FileAttributes]::ReadOnly)
    $sourceBefore = Read-SampleState
    Record-Event "sample_before $sourceBefore"
    $pointer = [LabNative]::Pointer()
    if ([LabNative]::Owner([LabNative]::GetForegroundWindow()) -ne [LabNative]::ShellPid() -and $toggle) {
        throw 'Foreground changed. Skipping the drop.'
    }
    Invoke-SampleDrop $panel ([int]($w/2)) $y $sample -MoveOnly
    Test-That ((Read-Layout).groups[1].tabs[2].content.Links -notcontains $sample) 'MOVE-only source rejected'
    Invoke-SampleDrop $panel ([int]($w/2)) $y $sample
    Wait-Layout {param($s) $s.groups[1].tabs[2].content.Links -contains $sample} 'OLE insertion' 1200
    $afterPointer = [LabNative]::Pointer()
    Test-That ($pointer.x -eq $afterPointer.x -and $pointer.y -eq $afterPointer.y) 'cursor restored'
    $t = Get-FrameRect $panels[1]
    Invoke-PanelDrag $panel $x $y ($t.l+120-$r.l) ($t.t+160-$r.t)
    $null = Sync-Frame
    Test-That ((Read-Layout).groups[1].tabs[2].content.Links -contains $source) 'mapping rejects writes'
    Save-Panel $panel 'live-link' -Visible

    Stop-Trial
    $file = Join-Path $profileDir 'layout.json'
    $snapshot = Get-Content -Raw -LiteralPath $file | ConvertFrom-Json
    $snapshot.layout.groups[2].tabs[0].title = '测试收纳'
    $snapshot.layout.groups[2].tabs[0].content = [pscustomobject]@{Links=@()}
    $snapshot | ConvertTo-Json -Depth 16 -Compress | Set-Content -LiteralPath $file -Encoding utf8NoBOM
    Start-Trial
    $panel = $panels[2]
    $dest = $panels[3]
    $d = Get-FrameRect $dest
    Test-That ((Read-Layout).groups[1].tabs[2].content.Links[1] -eq $sample) 'link order survived restart'
    Invoke-PanelDrag $panel ([int]($w*0.15)) $y ($d.l+120-$r.l) ($d.t+160-$r.t)
    Wait-Layout {param($s) $s.groups[1].tabs[2].content.Links -notcontains $sample -and
        $s.groups[2].tabs[0].content.Links[0] -eq $sample} 'drag reference between groups' 1200
    Save-Panel $dest 'live-transfer' -Visible
    $found = $false
    foreach ($ratio in 0.23,0.15,0.29,0.34) {
        $freeX = [int]($screens[0].w*$ratio)
        $freeY = [int]($screens[0].h*0.80)
        $under = [LabNative]::WindowFromPoint([LabNative]::Pack($freeX,$freeY))
        if ([LabNative]::IsDesktopSurface($under)) {
            Record-Event "desktop_hit=$([LabNative]::Describe($under))"
            $found = $true
            break
        }
    }
    Test-That $found 'uncovered desktop area found'
    Invoke-PanelDrag $dest ([int](38*$unit)) ([int](55*$unit)) ($freeX-$d.l) ($freeY-$d.t)
    Wait-Layout {param($s) $s.groups[2].tabs[0].content.Links.Count -eq 0} 'drag out removes only the reference' 1200
    $sourceAfter = Read-SampleState
    Record-Event "sample_after $sourceAfter"
    Test-That ($sourceAfter -eq $sourceBefore) 'OLE source intact at original path including attributes and timestamps'
    if ($screens.Count -gt 1) {
        $second = $screens[1]
        $p = $panels[1]
        Invoke-PanelDrag $p ([int](110*$unit)) ([int](14*$unit)) ($second.x+320-$t.l) ($second.y+120-$t.t)
        Wait-Layout {param($s) $s.groups[0].rect.display -ne $layout.groups[0].rect.display} 'cross screen including real destination' 1200
        Start-Sleep -Milliseconds 240
        $moved = Get-FrameRect $p
        $hit = [LabNative]::WindowFromPoint([LabNative]::Pack((($moved.l+$moved.r)/2),(($moved.t+$moved.b)/2)))
        if (Test-PanelHit $p $hit) {
            Save-Panel $p 'live-secondary' -Visible
        } else {
            Record-Event 'Secondary panel behind an ordinary window'
            Save-Panel $p 'secondary-occluded'
        }
    }
} finally {
    if ($toggle) {
        if ([LabNative]::Owner([LabNative]::GetForegroundWindow()) -eq [LabNative]::ShellPid() -and
            ![LabNative]::HasHeldKey() -and !(Get-Process LogonUI -ErrorAction SilentlyContinue | Where-Object SessionId -eq (Get-Process -Id $PID).SessionId)) {
            [LabNative]::WinD()
            Start-Sleep -Milliseconds 600
            if ([LabNative]::RestorePrevious($oldWindow,$oldPid)) { Start-Sleep -Milliseconds 300 }
        }
        $restored = [LabNative]::GetForegroundWindow() -eq $oldWindow
        Record-Event "previous_foreground_restored=$restored"
        if (!$restored -and [LabNative]::IsIconic($oldWindow)) { throw 'Prior window is still minimized' }
    }
}
