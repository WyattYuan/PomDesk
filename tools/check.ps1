#Requires -Version 7.0
param(
    [string]$Name=('qa-'+[guid]::NewGuid().ToString('N').Substring(0,8)),
    [ValidateSet('smoke','desktop','performance','record','recover','menus','picker','input','open','organize')][string]$Test='smoke',
    [switch]$ShowDesktop, [switch]$Offscreen,
    [ValidateSet('native','d2d')][string]$Renderer='native',
    [string]$BinDir=(Join-Path $PSScriptRoot '../release/v0.6'),
    [string]$OutDir=(Join-Path $PSScriptRoot '../evidence/v0.6'))
$ErrorActionPreference='Stop'
$root=(Resolve-Path "$PSScriptRoot/..").Path
$BinDir=(Resolve-Path -LiteralPath $BinDir).Path
$exe=Join-Path $BinDir 'PomDesk.exe'
if ($Name -notmatch '^[a-zA-Z0-9_-]{1,40}$') {throw 'Invalid profile'}
# Profile::acquire uses the same lower-case key for the mutex and lab root.
$Name=$Name.ToLowerInvariant()
$profileDir=Join-Path $BinDir "lab/$Name"
if (Test-Path -LiteralPath $profileDir) {throw 'The QA profile already exists. Choose a fresh name.'}
$null=New-Item -ItemType Directory -Force -Path $OutDir
$OutDir=(Resolve-Path $OutDir).Path
$log=Join-Path $OutDir "$Test.txt"

. (Join-Path $PSScriptRoot 'desktop-fixture.ps1')

$script:app=$null;$script:hub=0
$before=Read-DesktopSignature
$hash=(Get-FileHash -LiteralPath $exe).Hash
Set-Content -LiteralPath $log -Encoding utf8 -Value "$(Get-Date -Format o) sha256=$hash"
Record-Event $before
Record-Event "session_locked=$([bool](Get-Process LogonUI -ErrorAction SilentlyContinue | Where-Object SessionId -eq (Get-Process -Id $PID).SessionId))"
function Save-ScaledPanel([long]$Handle, [string]$Label) {
    if ($Offscreen) {
        Save-Panel $Handle "$Label-first"
        $wait=[Diagnostics.Stopwatch]::StartNew()
        do {
            $report=Sync-Frame
            if (!$report.busy) { break }
            Start-Sleep -Milliseconds 10
        } while ($wait.ElapsedMilliseconds -lt 5000)
        Test-That (!$report.busy -and !$report.errors) "new icon size ready after $Label-first in $($wait.ElapsedMilliseconds)ms, cached=$($report.icons)"
    }
    Save-Panel $Handle $Label
}

try {
    if ($Offscreen -and $Test -notin 'organize','performance','recover') {throw 'Unsupported offscreen test'}
    if ($Test -in 'desktop','input','smoke') {
        $sampleRoot=Join-Path $profileDir desktop
        $null=New-Item -Type Directory -Path $sampleRoot -Force
        foreach ($i in 1..6){[IO.File]::WriteAllText((Join-Path $sampleRoot "样例$i.url"),'[InternetShortcut]')}
    }
    if ($Test -eq 'organize' -or $Offscreen) {
        $testDesktop=Join-Path $profileDir desktop
        $null=New-Item -Type Directory -Path "$testDesktop/资料" -Force
        foreach($item in '日程.txt','插图.png','备份.zip','样例.bin','网址.url') {
            [IO.File]::WriteAllText((Join-Path $testDesktop $item),'sample')
        }
    }
    if($Test -in 'recover','performance' -and $Offscreen) {
        foreach ($child in '知识库','项目','学习','笔记','图片','资料','归档'){
            $null=[IO.Directory]::CreateDirectory("$profileDir/samples/Active/$child")
        }
        $null=[IO.Directory]::CreateDirectory("$profileDir/samples/Pictures")
    }
    Start-Trial
    if ($Test -eq 'organize') {
        $cli = Join-Path $BinDir 'pomdesk-cli.exe'
        if (Test-Path -LiteralPath $cli -PathType Leaf) {
            . (Join-Path $PSScriptRoot 'organize-cli-check.ps1')
        } else {
            # The 0.6 fixture expects automatic sorting into virtual references.
            . (Join-Path $PSScriptRoot 'organize-check.ps1')
        }
    }
    if ($Test -eq 'recover') {
        $state=Read-Layout
        $p=$panels[2];$r=Get-FrameRect $p
        $width=$r.r-$r.l;$height=$r.b-$r.t
        $unit=$screens[0].dpi/96
        Invoke-PanelClick $p ([int]($width*2.5/6)) ([int](45*$unit))
        Wait-Layout {param($s) $s.groups[1].active -eq 2} 'switch tab by click'
        Save-Panel $p 'empty-tab'
        Invoke-PanelClick $p ([int]($width*3.5/6)) ([int](45*$unit))
        Wait-Layout {param($s) $s.groups[1].active -eq 3} 'return to shortcuts'
        $px=[int](90*$unit);$py=[int](14*$unit)
        $h=$panels[1]
        Invoke-PanelClick $h $px $py 0x203
        Wait-Layout {param($s) $s.groups[0].folded} 'fold title'
        Save-Panel $h 'folded'
        $fold=Get-FrameRect $h
        Test-That ((($fold.b-$fold.t) -eq [int](30*$unit))) 'fold height'
        Invoke-PanelClick $h $px $py 0x203
        Wait-Layout {param($s) !$s.groups[0].folded} 'unfold title'
        Invoke-PanelDrag $p ($width-2) ($height-2) ($width-82) ($height-62)
        $original=$state.groups[1].rect
        Wait-Layout {param($s) $s.groups[1].rect.w -lt $original.w -and $s.groups[1].rect.h -lt $original.h} 'resize corner'
        $start=Get-FrameRect $h
        if ($screens.Count -gt 1) {
            $second=$screens[1]
            Invoke-PanelDrag $h $px $py ($second.x+310-$start.l) ($second.y+125-$start.t)
            Wait-Layout {param($s) $s.groups[0].rect.display -ne $state.groups[0].rect.display} 'cross monitor drag'
            $actual=Get-FrameRect $h
            Test-That (($actual.l -ge $second.x) -and ($actual.r -le $second.x+$second.w) -and ($actual.t -ge $second.y) -and ($actual.b -le $second.y+$second.h)) 'inside secondary work area'
            Test-That ([math]::Abs($actual.r-$actual.l-$state.groups[0].rect.w*$second.dpi/96) -le 1) 'scaled width'
            Save-ScaledPanel $h 'secondary'
        } else {
            Invoke-PanelDrag $h $px $py ($px+72) ($py+30)
            Wait-Layout {param($s) $s.groups[0].rect.x -gt $state.groups[0].rect.x} 'move group'
        }
        Invoke-PanelClick $panels[4] $px $py 0x203
        Wait-Layout {param($s) $s.groups[3].folded} 'second fold'
        $last=Get-FrameRect $h
        $handles=@($panels.Values);$layout=Join-Path $profileDir 'layout.json'
        Stop-Trial
        foreach ($old in $handles) {Test-That (![LabNative]::IsWindow($old)) 'box HWND destroyed'}
        $saved=(Get-FileHash $layout).Hash
        Start-Trial
        $after=Get-FrameRect $panels[1]
        Test-That ($last.l -eq $after.l -and $last.t -eq $after.t -and $last.r -eq $after.r -and $last.b -eq $after.b) 'physical position restored'
        Test-That ((Get-FileHash $layout).Hash -eq $saved) 'restart preserves layout bytes'
        if ($Offscreen -and $screens.Count -gt 1) {
            # Restarting here makes the reverse transition a cold icon-size request.
            Save-Panel $panels[1] 'secondary-restored'
            $scale=$screens[1].dpi/96
            Invoke-PanelDrag $panels[1] ([int](90*$scale)) ([int](14*$scale)) ($start.l+$px-$after.l) ($start.t+$py-$after.t)
            Wait-Layout {param($s) $s.groups[0].rect.display -eq $state.groups[0].rect.display} 'return to primary screen'
            Save-ScaledPanel $panels[1] 'primary-return'
        }
        if ([LabNative]::Send($hub,$app.Id,[LabNative]::RegisterWindowMessageW('TaskbarCreated'),0)) {
            Start-Sleep -Milliseconds 500
            Test-That (([LabNative]::Owner($panels[1]) -eq $app.Id) -and !$app.HasExited) 'duplicate taskbar signal preserves instance'
        }
    }

    if ($Test -eq 'desktop') {
        . (Join-Path $PSScriptRoot 'desktop-check.ps1')
    }

    if ($Test -eq 'performance') {
        $boot=@($startup)
        for ($i=1;$i -le 7;$i++) {
            Stop-Trial
            Start-Trial
            $boot+=$startup
        }
        $boot|Export-Csv -LiteralPath "$OutDir/startup.csv"
        if ($Offscreen) {
            foreach ($id in 1..4) { Measure-FilePaint $id }
            $metrics=Sync-Frame
            Test-That ($metrics.errors -eq 0 -and (($Renderer -eq 'd2d') -eq ($metrics.draws -gt 0))) 'expected renderer warmed up'
        }
        $rows=@()
        Start-Sleep -Milliseconds 1200
        $clock=[Diagnostics.Stopwatch]::StartNew()
        foreach ($i in 0..6) {
            if ($i) {Start-Sleep -Seconds 5}
            $app.Refresh()
            $rows+=[pscustomobject]@{ms=$clock.ElapsedMilliseconds;cpu_ms=$app.TotalProcessorTime.TotalMilliseconds;cycles=[LabNative]::Cycles($app.Handle);ws=$app.WorkingSet64;private=$app.PrivateMemorySize64;gdi=[LabNative]::GetGuiResources($app.Handle,0);user=[LabNative]::GetGuiResources($app.Handle,1)}
        }
        $rows|Export-Csv -LiteralPath "$OutDir/idle.csv"
        $r=Get-FrameRect $panels[2];$w=$r.r-$r.l
        $timings=@()
        $app.Refresh();$base=$app.TotalProcessorTime.TotalMilliseconds
        foreach ($i in 0..20) {
            $watch=[diagnostics.stopwatch]::StartNew()
            $null=Sync-Frame
            $timings+=[pscustomobject]@{action='barrier';index=$i;ms=[math]::Round($watch.Elapsed.TotalMilliseconds,3)}
        }
        foreach ($i in 0..39) {
            $tab=2+$i%2
            $x=[int]($w*($tab+0.5)/6)
            $watch=[diagnostics.stopwatch]::StartNew()
            Invoke-PanelClick $panels[2] $x ([int](45*$screens[0].dpi/96))
            $null=Sync-Frame
            $timings+=[pscustomobject]@{action='tab';index=$i;ms=[math]::Round($watch.Elapsed.TotalMilliseconds,3)}
            Start-Sleep -Milliseconds 42
            if ($i -eq 0 -or $i -eq 39) {Test-That ((Read-Layout).groups[1].active -eq $tab) "tab reached $tab"}
        }
        $app.Refresh()
        Record-Event "interaction_ms=$($app.TotalProcessorTime.TotalMilliseconds-$base) final_gdi=$([LabNative]::GetGuiResources($app.Handle,0))"
        $panel=$panels[1]
        $r=Get-FrameRect $panel
        Send-Panel $panel 0x201 250 22 1
        $null=Sync-Frame
        foreach ($i in 1..40) {
            $step=if ($i -le 20) {$i} else {40-$i}
            $now=Get-FrameRect $panel
            $dx=$r.l+6*$step-$now.l
            $dy=$r.t-$now.t
            $watch=[diagnostics.stopwatch]::StartNew()
            Send-Panel $panel 0x200 (250+$dx) (22+$dy) 1
            $null=Sync-Frame
            $timings+=[pscustomobject]@{action='drag';index=$i;ms=[math]::Round($watch.Elapsed.TotalMilliseconds,3)}
            if ($i -eq 20) {Test-That (((Get-FrameRect $panel).l-$r.l) -eq 120) 'drag actually moved 120 pixels'}
        }
        Send-Panel $panel 0x202 250 22
        $null=Sync-Frame
        Test-That ((Get-FrameRect $panel).l -eq $r.l) 'drag returned to initial position'
        $timings|Export-Csv -LiteralPath "$OutDir/timings.csv"
    }

    if ($Test -eq 'menus') {
        Test-BoxCommands
        $h=$panels[2]
        Invoke-Menu $h 240 22 '创建盒子'
        Submit-Name '测试收纳'
        Wait-Layout {param($s) $s.groups.Count -eq 5 -and $s.groups[4].tabs[0].title -eq '测试收纳'} 'new box'
        $parent=[LabNative]::GetParent($h)
        $g=[LabNative]::FindWindowExW($parent,0,'PomDesk.Box.1','PomDesk 5').ToInt64()
        Test-That ([LabNative]::Owner($g) -eq $app.Id) 'created box'
        Invoke-Menu $g 220 24 '新建标签…'
        Submit-Name '工作清单'
        Wait-Layout {param($s) $s.groups[4].tabs.Count -eq 2 -and $s.groups[4].active -eq 1} 'add tab'
        Invoke-Menu $g 220 24 '重命名标签…'
        Submit-Name '课程计划'
        Wait-Layout {param($s) $s.groups[4].tabs[1].title -eq '课程计划'} 'rename tab'
        Invoke-Menu $g 220 24 '标签左移'
        Wait-Layout {param($s) $s.groups[4].tabs[0].title -eq '课程计划'} 'reorder tabs'
        Save-Panel $g 'new-group'
        Invoke-Menu $g 220 24 '解散盒子'
        $dialog=Find-Owned '#32770'
        if (![LabNative]::Send($dialog,$app.Id,0x111,6)) {throw 'dialog lost'}
        Wait-Layout {param($s) $s.groups[4].tabs.Count -eq 1} 'remove tab'
        Invoke-Menu $g 220 24 '解散盒子'
        $dialog=Find-Owned '#32770'
        if (![LabNative]::Send($dialog,$app.Id,0x111,6)) {throw 'dialog lost'}
        Wait-Layout {param($s) $s.groups.Count -eq 4} 'delete group'
        Invoke-Menu $h 220 24 '撤销上次布局更改'
        Wait-Layout {param($s) $s.groups.Count -eq 5} 'undo group deletion'
    }

    if ($Test -eq 'record') {
        Stop-Trial
        $fixture=Join-Path $profileDir 'readonly'
        $null=New-Item -ItemType Directory -Path $fixture -ErrorAction Stop
        foreach ($n in 1..42) {
            [IO.File]::WriteAllText((Join-Path $fixture "文档 $n.txt"),"fixture $n")
        }
        $sourceFile=Join-Path $fixture '文档 1.txt'
        $sourceHash=(Get-FileHash -LiteralPath $sourceFile).Hash
        $file=Join-Path $profileDir 'layout.json'
        $data=Get-Content -LiteralPath $file -Raw |ConvertFrom-Json
        $data.layout.groups[0].tabs[0].content=[pscustomobject]@{Links=@($sourceFile)}
        $data.layout.groups[0].tabs[0].title='课程作业'
        $data.layout.groups[3].tabs[0].content=[pscustomobject]@{Folder=$fixture}
        $data.layout.groups[3].tabs[0].title='目录测试'
        $data|ConvertTo-Json -Depth 16 -Compress|Set-Content -LiteralPath $file -Encoding utf8NoBOM
        Start-Trial
        $count=(Sync-Frame).paths
        Test-That ($count -ge 42) 'mapped folder populated'
        $h=$panels[4]
        Save-Panel $h 'folder-top'
        $bounds=Get-FrameRect $h
        Send-Panel $h 0x20a ($bounds.l+100) ($bounds.t+180) (-120 -shl 16)
        $null=Sync-Frame
        Start-Sleep -Milliseconds 380
        Save-Panel $h 'folder-scroll'
        Test-That ((Get-FileHash "$OutDir/folder-top.png").Hash -ne (Get-FileHash "$OutDir/folder-scroll.png").Hash) 'scroll changed visible rows'
        $extra=Join-Path $fixture 'extra.md'
        [IO.File]::WriteAllText($extra,'sample')
        Wait-Count ($count+1)
        Remove-Item -LiteralPath $extra
        Wait-Count $count
        Test-That ((Get-FileHash -LiteralPath $sourceFile).Hash -eq $sourceHash) 'directory sample unchanged'
        $savePath=Join-Path $profileDir 'layout.json'
        $hash0=(Get-FileHash $savePath).Hash
        $handles=@($panels.Values)
        $p=$app
        $p.Kill()
        if (!$p.WaitForExit(3000)) {throw 'test app termination timeout'}
        $script:app=$null
        Start-Sleep -Milliseconds 320
        Test-That ((Get-FileHash $savePath).Hash -eq $hash0) 'forced process exit preserves saved snapshot'
        foreach ($hw in $handles) {Test-That (![LabNative]::IsWindow($hw)) 'box destroyed on abrupt exit'}
        Start-Trial
        Test-That ((Sync-Frame).paths -eq $count) 'reload mapped contents'
        Test-That ((Read-Layout).groups[0].tabs[0].content.Links[0] -eq $sourceFile) 'link path preserved'
    }

    if ($Test -eq 'input') {
        $h=$panels[2];$bounds=Get-FrameRect $h
        $sc=$screens[0].dpi/96
        $x=[int](39*$sc);$y=[int](90*$sc)
        $x0=$bounds.l+$x;$y0=$bounds.t+[int](42*$sc)
        foreach ($idx in 1..3) {Send-Panel $h 0x20a $x0 $y0 (30 -shl 16)}
        $null=Sync-Frame
        Test-That ((Read-Layout).groups[1].active -eq 3) 'partial wheel input does not skip tabs'
        Send-Panel $h 0x20a $x0 $y0 (30 -shl 16)
        Wait-Layout {param($s) $s.groups[1].active -eq 2} 'four small deltas advance one tab'
        Send-Panel $h 0x20a $x0 $y0 (-120 -shl 16)
        Wait-Layout {param($s) $s.groups[1].active -eq 3} 'return to original tab'
        $beforeDrag=(Get-FileHash (Join-Path $profileDir 'layout.json')).Hash
        if ((Read-Layout).groups[1].tabs[3].content.Links.Count) {
            Send-Panel $h 0x201 $x $y 1
            Send-Panel $h 0x200 ($x+90) ($y+120) 1
            $null=Sync-Frame
            $parent=[LabNative]::GetParent($h)
            $hint=[LabNative]::FindWindowExW($parent,0,'PomDesk.Box.1','PomDesk Drag')
            Test-That ([LabNative]::Owner($hint) -eq $app.Id -and ![LabNative]::IsWindowEnabled($hint)) 'drag indicator ignores input'
            Save-Panel $hint.ToInt64() 'drag-hint'
            Send-Panel $h 0x205 ($x+90) ($y+120)
            $null=Sync-Frame
            Test-That (![LabNative]::IsWindow($hint)) 'cancel removes indicator'
            Test-That ((Get-FileHash (Join-Path $profileDir 'layout.json')).Hash -eq $beforeDrag) 'cancel preserves layout'
        }
    }
    if ($Test -eq 'picker') {
        $sampleDir=Join-Path $profileDir '只读 目录'
        $null=New-Item -ItemType Directory -Path $sampleDir
        $sample=Join-Path $sampleDir '参考 项目.txt'
        [IO.File]::WriteAllText($sample,'PomDesk test')
        $digest=(Get-FileHash -LiteralPath $sample).Hash
        $h=$panels[2]
        Invoke-Menu $h 240 22 '创建映射盒子'
        Submit-Path '选择要映射的文件夹' $sampleDir
        Wait-Layout {param($s) $s.groups.Count -eq 5 -and $s.groups[4].tabs[0].content.Folder -eq $sampleDir} 'select directory via IFileOpenDialog'
        Invoke-Menu $h 240 22 '添加文件引用…'
        Submit-Path '添加引用，不移动原文件' $sample
        Wait-Layout {param($s) $s.groups[1].tabs[3].content.Links -contains $sample} 'add file via IFileOpenDialog'
        Test-That ((Get-FileHash -LiteralPath $sample).Hash -eq $digest) 'picker source intact'
    }
    if ($Test -eq 'open') {
        Stop-Trial
        $sampleDir = Join-Path $profileDir '只读目录'
        $child = Join-Path $sampleDir "打开测试 $Name"
        $null = New-Item -ItemType Directory -Path $child -Force
        $file = Join-Path $profileDir 'layout.json'
        $data = Get-Content -LiteralPath $file -Raw | ConvertFrom-Json
        $data.layout.groups[3].tabs[0].content = [pscustomobject]@{ Folder=$sampleDir }
        $data | ConvertTo-Json -Depth 16 -Compress | Set-Content -LiteralPath $file -Encoding utf8NoBOM
        Start-Trial
        $shell = New-Object -ComObject Shell.Application
        $priorFrames = @($shell.Windows() | ForEach-Object { [long]$_.HWND })
        $frame = [LabNative]::FindWindowExW(0,0,'CabinetWClass',$null)
        while ($frame -ne 0) {
            $priorFrames += $frame.ToInt64()
            $frame = [LabNative]::FindWindowExW(0,$frame,'CabinetWClass',$null)
        }
        if ([LabNative]::IdleMs() -lt 45000 -or [LabNative]::HasHeldKey()) {throw 'Busy session'}
        $p = $panels[4]
        $x = [int](38*$screens[0].dpi/96)
        $y = [int](56*$screens[0].dpi/96)
        Invoke-PanelClick $p $x $y
        Invoke-PanelClick $p $x $y 0x203
        Start-Sleep -Milliseconds 400
        Invoke-Menu $p ($x*3) ($y*2) '在资源管理器打开当前目录'
        $timer = [Diagnostics.Stopwatch]::StartNew()
        $opened = $null
        do {
            Start-Sleep -Milliseconds 100
            $windows = @($shell.Windows())
            foreach ($window in $windows) {
                if ($window.Busy -or $window.LocationName -ne "打开测试 $Name") {continue}
                if ($window.Document.Folder.Self.Path -eq $child) {
                    $opened = $window
                    break
                }
            }
        } while (!$opened -and $timer.ElapsedMilliseconds -lt 6500)
        Test-That ($null -ne $opened) 'Explorer opened the current mapped folder from the context menu'
        $openedFrame = [long]$opened.HWND
        $tabs = @($shell.Windows() | Where-Object { [long]$_.HWND -eq $openedFrame })
        if (!$openedFrame -or $priorFrames -contains $openedFrame -or $tabs.Count -ne 1 -or
            $opened.Document.Folder.Self.Path -ne $child -or [LabNative]::IdleMs() -lt 2000) {
            throw 'Test used a shared or changed window. Left it open.'
        }
        $opened.Quit()
        for ($i=0; $i -lt 25 -and [LabNative]::IsWindow($openedFrame); $i++) { Start-Sleep -Milliseconds 100 }
        Test-That (![LabNative]::IsWindow($openedFrame)) 'closed only the new test folder window'
    }
    if ($Test -eq 'smoke') {
        Test-That ($panels.Count -eq 4) 'four groups'
        foreach ($i in 1..4) {
            $h=$panels[$i]
            Test-That ([LabNative]::IsWindowVisible($h) -and [LabNative]::Owner([LabNative]::GetParent($h)) -eq [LabNative]::ShellPid()) "shell child $i"
            Save-Panel $h "group-$i"
        }
        $state=Read-Layout
        Record-Event "shortcut_count=$($state.groups[1].tabs[3].content.Links.Count)"
        $dup=Start-Process -FilePath $exe -ArgumentList '--lab',$Name -WindowStyle Hidden -PassThru
        Test-That ($dup.WaitForExit(3000) -and $dup.ExitCode -eq 0) 'second instance exits'
        $popup=Find-Owned '#32768'
        Test-That ([LabNative]::Choices($popup,$app.Id) -contains '退出 PomDesk') 'original process shows desktop menu'
        $null=[LabNative]::Send($script:hub,$app.Id,0x1f,0)
        Start-Sleep -Milliseconds 120
        $quit=Start-Process -FilePath $exe -ArgumentList '--lab',$Name,'--quit' -WindowStyle Hidden -PassThru
        Test-That ($quit.WaitForExit(3000) -and $quit.ExitCode -eq 0 -and $app.WaitForExit(3500) -and $app.ExitCode -eq 0) 'quit via command line'
        foreach ($p in $panels.Values) {Test-That (![LabNative]::IsWindow($p)) 'no remaining window'}
    }
} catch {Record-Event "error=$_ line=$($_.InvocationInfo.ScriptLineNumber)";throw} finally {
    try {Stop-Trial} finally {
        $after=Read-DesktopSignature
        Record-Event $after
        $null=[LabNative]::SetThreadDpiAwarenessContext($prev)
        if ($before -ne $after) {throw 'Desktop metadata changed'}
    }
}
