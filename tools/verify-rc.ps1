#Requires -Version 7.0
[CmdletBinding()]
param(
    [string]$BinDir=(Join-Path $PSScriptRoot '../release/v1.0.14'),
    [string]$OutDir=(Join-Path $PSScriptRoot '../evidence/v1.0.14/boxes')
)
$ErrorActionPreference='Stop'
$root=(Resolve-Path "$PSScriptRoot/..").Path
$Name='rc-'+[guid]::NewGuid().ToString('N')
$stage=Join-Path $root "target/$Name"
$exe=Join-Path $stage 'PomDesk.exe'
$profileDir=Join-Path $stage "lab/$Name"
$Offscreen=$true
$Renderer='d2d'
$Test='boxes'
$OutDir=[IO.Directory]::CreateDirectory($OutDir).FullName
$log=Join-Path $OutDir 'windows.txt'
$script:app=$null
$script:hub=0
. (Join-Path $PSScriptRoot 'desktop-fixture.ps1')

function New-BoxFixture {
    $sampleBase=Join-Path $profileDir 'samples'
    $active=Join-Path $sampleBase 'Active'
    $documents=Join-Path $sampleBase '项目文档'
    $images=Join-Path $sampleBase '影像'
    $desktop=Join-Path $profileDir 'desktop'
    $missing=Join-Path $profileDir '收藏'
    foreach ($path in $sampleBase,$active,$documents,$images,$desktop) {
        $null=[IO.Directory]::CreateDirectory($path)
    }
    $dirs='01 计算机网络','02 操作系统','03 软件构造','04 密码学','05 体系结构','工作资料','归档'
    foreach($folder in $dirs) {$null=[IO.Directory]::CreateDirectory("$active/$folder")}
    foreach($n in 1..3){[IO.File]::WriteAllText("$active/$($dirs[0])/讲义 $n.txt","chapter $n")}
    foreach ($n in 1..36) {
        $name='课程笔记 · 第 {0:d2} 章' -f $n
        $path=Join-Path $documents "$name.txt"
        [IO.File]::WriteAllText($path,"chapter $n")
        $age=if ($n -le 5) { 0 } elseif ($n -le 10) { 1 } else { 10 }
        [IO.File]::SetLastWriteTime($path,[DateTime]::Today.AddDays(-$age).AddHours(8))
    }
    $reference=Join-Path $desktop '留在桌面.txt'
    [IO.File]::WriteAllText($reference,'unchanged')
    $tabs=@(@{title='旧版';content=@{Links=@($reference)}},
        @{title='素材';content=@{Folder=$images}},@{title='收藏';content=@{Folder=$missing}},
        @{title='待办';content=@{Notes=@(@{text='整理实验数据';done=$true},@{text='检查项目文档';done=$false},@{text='归档课程笔记';done=$false})}})
    $groups=@(
        @{id=1;folded=$false;rect=@{display='';x=198;y=8;w=559;h=444};active=0;tabs=@(@{title='Active';content=@{Folder=$active}})},
        @{id=2;folded=$false;rect=@{display='';x=757;y=8;w=615;h=444};active=0;tabs=$tabs},
        @{id=3;folded=$false;rect=@{display='';x=604;y=452;w=438;h=320};active=0;tabs=@(@{title='项目文档';content=@{Folder=$documents};order=@{dates=$true}})}
    )
    @{version=1;layout=@{groups=$groups}}|ConvertTo-Json -Depth 12 | Set-Content -LiteralPath "$profileDir/layout.json" -Encoding utf8NoBOM
}
function Test-LabProfile {
    $layout=Read-Layout
    Test-That ($panels.Count -eq 3 -and $layout.groups.Count -eq 3) 'three boxes restored from legacy data'
    Test-That ($layout.groups[1].tabs[0].content.Links.Count -eq 1) 'legacy reference retained only for preview'
    foreach($h in $panels.Values){
        Test-That ([LabNative]::Owner($h) -eq $app.Id -and ![LabNative]::IsWindowVisible($h)) 'hidden lab panel owned by expected PID'
    }
    $summary=Sync-Frame
    Test-That ($summary.paths -eq 43 -and $summary.view -eq 'Direct2D' -and !$summary.errors) '36 documents and seven directories include no legacy icons'
    $list=[LabNative]::FindWindowExW($panels[2],0,'SysListView32','文件')
    Test-That ($list -ne [IntPtr]::Zero -and [LabNative]::ListValue($list,$app.Id,0x1004,0,0) -eq 0) 'no duplicate legacy item in child control'
    Test-That ((Get-ChildItem -LiteralPath "$profileDir/history" -File).Count -ge 1) 'created pre-upgrade checkpoint'
}
function Test-FileRename([long]$list) {
    # Only send messages to the current hidden lab. The first item in the
    # grouped list is a heading, so use the current Home selection.
    $dir=Join-Path $profileDir 'samples/项目文档'
    $before=@(Get-ChildItem -LiteralPath $dir -File)
    foreach ($cancel in $true,$false) {
        if (![LabNative]::Send($list,$app.Id,0x100,0x71)) {throw 'Lost F2 target'}
        $null=Sync-Frame
        $edit=[LabNative]::ListValue($list,$app.Id,0x1018,0,0)
        Test-That ($edit -ne 0) 'F2 opens the native label editor'
        $label=if ($cancel) {'取消.txt'} else {'已重命名.txt'}
        Test-That ([LabNative]::SetLabel($edit,$app.Id,$label)) 'replace selected label in lab'
        $key=if ($cancel) {0x1b} else {0x0d}
        if (![LabNative]::Send($edit,$app.Id,0x100,$key)) {throw 'Lost label editor'}
        Wait-Count 43
        Test-That ([LabNative]::ListValue($list,$app.Id,0x1018,0,0) -eq 0) 'label editor closed'
        $missing=@($before | Where-Object {!(Test-Path -LiteralPath $_.FullName)})
        if ($cancel) {
            Test-That (!$missing.Count -and !(Test-Path -LiteralPath "$dir/$label")) 'Escape preserves original names'
        } else {
            Test-That ($missing.Count -eq 1 -and $missing[0].BaseName -match '第 (\d+) 章$' -and
                [IO.File]::ReadAllText("$dir/$label") -eq "chapter $([int]$Matches[1])") 'Enter renames one document with its original content'
        }
    }
}
function Test-LabInput {
    $unit=$screens[0].dpi/96
    $a=$panels[1];$b=$panels[2]
    $p=Get-FrameRect $a
    $w=$p.r-$p.l
    $h=$p.b-$p.t
    Save-Panel $a 'active'
    Save-Panel $b 'legacy'
    Save-Panel $panels[3] 'documents'
    $dates=[LabNative]::FindWindowExW($panels[3],0,'SysListView32','文件')
    Test-That ($dates -ne [IntPtr]::Zero) 'grouped files keep their native list'
    $initial=[LabNative]::ListValue($dates,$app.Id,0x1004,0,0)
    foreach ($collapsed in 1,0) {
        Send-Panel $dates 0x201 (12*$unit) (9*$unit) 1
        Send-Panel $dates 0x202 (12*$unit) (9*$unit)
        Wait-Layout {param($s) $s.groups[2].tabs[0].order.collapsed -eq $collapsed} "date section collapsed=$collapsed"
        Wait-Count 43
        $current=[LabNative]::ListValue($dates,$app.Id,0x1004,0,0)
        if ($collapsed) {
            Test-That ($current -lt $initial) 'section collapse removes only visible slots'
            Save-Panel $panels[3] 'collapsed'
        } else {
            Test-That ($current -eq $initial) 'section opens at full count'
        }
    }
    foreach ($key in 0x23,0x24) {
        foreach ($msg in 0x100,0x101) {
            if (![LabNative]::Send($dates,$app.Id,$msg,$key)) { throw 'Lost grouped file list' }
        }
        Wait-Count 43
        $index=[LabNative]::ListValue($dates,$app.Id,0x100c,-1,2)
        if ($key -eq 0x23) {
            Test-That ($index -eq ($initial-1)) 'End jumps to the final visible file'
            Save-Panel $panels[3] 'dates-end'
        } else {
            Test-That ($index -gt 0 -and $index -lt 12) 'Home skips the date heading'
            Save-Panel $panels[3] 'dates-home'
        }
    }
    Test-FileRename $dates
    Send-Panel $a 0x200 ($w/2) (14*$unit)
    $null=Sync-Frame
    Save-Panel $a 'hover'
    Invoke-PanelClick $a (41*$unit) (62*$unit)
    Invoke-PanelClick $a (41*$unit) (62*$unit) 0x203
    Wait-Count 39
    Save-Panel $a 'nested'
    Invoke-PanelClick $a ($w/2) ($h-14*$unit) 0x203
    Wait-Count 43
    Save-Panel $a 'selected'
    $list=[LabNative]::FindWindowExW($a,0,'SysListView32','文件')
    Test-That ([LabNative]::ListValue($list,$app.Id,0x100c,-1,2) -eq 0) 'return selects the directory just left'
    Invoke-PanelClick $a ($w/2) ($h-14*$unit) 0x203
    Test-That ((Sync-Frame).paths -eq 43) 'root double-click stays at root'
    Invoke-PanelClick $a (46*$unit) (14*$unit)
    Wait-Layout {param($s) $s.groups[0].tabs[0].compact} 'remember compact view'
    Wait-Count 43
    Save-Panel $a 'compact'
    Invoke-PanelClick $a (46*$unit) (14*$unit)
    Wait-Layout {param($s) !$s.groups[0].tabs[0].compact} 'restore icon view'
    Invoke-PanelDrag $a ($w-2) ($h-2) ($w-142*$unit) ($h-2)
    Wait-Layout {param($s) $s.groups[0].rect.w -lt 510} 'resize without zoom'
    Wait-Count 43
    Save-Panel $a 'narrow'
    $r=Get-FrameRect $b
    $width=$r.r-$r.l
    Invoke-PanelClick $b ($width*3.5/4) (45*$unit)
    Wait-Layout {param($s) $s.groups[1].active -eq 3} 'text tab'
    Save-Panel $b 'notes'
    Invoke-PanelClick $b ($width*2.5/4) (45*$unit)
    Wait-Layout {param($s) $s.groups[1].active -eq 2} 'missing directory'
    Start-Sleep -Milliseconds 300
    Save-Panel $b 'offline'
    $missing=[IO.Directory]::CreateDirectory("$profileDir/收藏").FullName
    [IO.File]::WriteAllText("$missing/已上线.txt",'ready')
    $timer=[Diagnostics.Stopwatch]::StartNew()
    do{
        Start-Sleep -Milliseconds 170
        $state=Sync-Frame
    }while(($state.paths -ne 44 -or $state.busy) -and $timer.ElapsedMilliseconds -lt 14000)
    Test-That ($state.paths -eq 44) 'missing directory reconnects unaided'
    Save-Panel $b 'reconnected'
    [IO.File]::WriteAllText("$missing/通知.txt",'new')
    Wait-Count 45
    Test-That ([IO.File]::ReadAllText("$profileDir/desktop/留在桌面.txt") -eq 'unchanged') 'original sample still on simulated desktop'
}

function Test-BoxTransitions {
    $unit=$screens[0].dpi/96
    $a=$panels[1];$b=$panels[2]
    $left=Get-FrameRect $a
    $right=Get-FrameRect $b
    $w=$right.r-$right.l
    $head=[int](14*$unit)
    $row=[int](45*$unit)
    Invoke-PanelClick $b ($w-46*$unit) $head
    $null=Sync-Frame
    Invoke-PanelDrag $b ($w/2) $head ($w/2-64*$unit) ($head+54*$unit)
    $null=Sync-Frame
    $fixed=Get-FrameRect $b
    Test-That ($fixed.l -eq $right.l -and $fixed.t -eq $right.t) 'lock keeps title drag in place'
    Invoke-PanelDrag $b ($w*2.5/4) $row ($w*1.5/4) $row
    Wait-Layout {param($s) $s.groups[1].tabs[1].title -eq '收藏' -and $s.groups[1].active -eq 1} 'reorder within locked box'
    Invoke-PanelClick $b ($w-46*$unit) $head
    $null=Sync-Frame
    $x=[int](($left.r-$left.l)/2)
    $destX=[int]($right.l+$w/2)
    $destY=$right.t+$head
    Send-Panel $a 0x201 $x $head 1
    Send-Panel $a 0x200 ($destX-$left.l) ($destY-$left.t) 1
    $null=Sync-Frame
    Start-Sleep -Milliseconds 470
    $now=Get-FrameRect $a
    Send-Panel $a 0x200 ($destX-$now.l) ($destY-$now.t) 1
    Send-Panel $a 0x202 ($destX-$now.l) ($destY-$now.t)
    Wait-Layout {param($s) $s.groups.Count -eq 2 -and ($s.groups | Where-Object id -eq 2).tabs.Count -eq 5} 'merge after dwelling on another title'
    Wait-Count 43
    Save-Panel $b 'merged'
    Invoke-PanelDrag $b ($w*4.5/5) $row ($left.l+$x-$right.l) ($left.t+$head-$right.t)
    Wait-Layout {param($s) $s.groups.Count -eq 3 -and ($s.groups | Where-Object id -eq 2).tabs.Count -eq 4} 'drag a tab out to detach'
    $layout=Read-Layout
    Test-That (($layout.groups.tabs | Where-Object title -eq 'Active').content.Folder -eq (Join-Path $profileDir "samples/Active")) 'detached mapping preserved'
    Test-That ((Get-ChildItem -LiteralPath "$profileDir/samples/Active" -Directory).Count -eq 7) 'group changes do not move files'
}

try {
    if(Test-Path -LiteralPath $stage){throw 'Unexpected staging collision'}
    $null=New-Item -ItemType Directory -Path $stage
    $owned=$true
    Copy-Item -LiteralPath (Join-Path $BinDir 'PomDesk.exe') -Destination $exe
    $before=Read-DesktopSignature
    Set-Content -LiteralPath $log -Value "$(Get-Date -Format o) sha256=$((Get-FileHash $exe).Hash)"
    Record-Event $before
    New-BoxFixture
    Start-Trial
    Test-LabProfile
    Test-LabInput
    $dup=Start-Process -FilePath $exe -ArgumentList '--lab',$Name -WindowStyle Hidden -PassThru
    Test-That ($dup.WaitForExit(3000) -and !$dup.ExitCode -and !$app.HasExited) 'second launch exits silently'
    Test-That ([LabNative]::OwnedWindow('#32768',$app.Id) -eq [IntPtr]::Zero) 'no native startup menu'
    $quit=Start-Process -FilePath $exe -ArgumentList '--lab',$Name,'--quit' -WindowStyle Hidden -PassThru
    Test-That ($quit.WaitForExit(3000) -and !$quit.ExitCode -and $app.WaitForExit(3500) -and !$app.ExitCode) 'normal quit of isolated profile'
    Stop-Trial
    Start-Trial
    Test-That ((Read-Layout).groups[1].active -eq 2 -and (Sync-Frame).paths -eq 45) 'layout and contents restored'
    Measure-FilePaint 1
    Test-BoxTransitions
} catch {
    Record-Event "error=$_ line=$($_.InvocationInfo.ScriptLineNumber)"
    throw
} finally {
    try {Stop-Trial} finally {
        $after=Read-DesktopSignature
        Record-Event $after
        $null=[LabNative]::SetThreadDpiAwarenessContext($prev)
        $path=(Resolve-Path -LiteralPath $stage).Path
        if ($owned -and $path -eq [IO.Path]::GetFullPath((Join-Path $root "target/$Name")) -and $Name -match '^rc-[a-f0-9]{32}$') {
            Remove-Item -LiteralPath $path -Recurse -Force
        }
        if($before -ne $after){throw 'Desktop metadata changed'}
    }
}
