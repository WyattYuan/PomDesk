# Exercise the control itself using messages scoped to the hidden --lab process.
function Get-FileView([long]$panel) {
    $list=[LabNative]::FindWindowExW($panel,0,'SysListView32','文件')
    if (!$list -or !(Test-PanelHit $panel $list)) { throw 'Missing native file view' }
    $list.ToInt64()
}
function Send-ListKey([long]$window,[int]$vk) {
    foreach ($m in 0x100,0x101) {
        if (![LabNative]::Send($window,$app.Id,$m,$vk)) {throw 'Control changed'}
    }
    $null=Sync-Frame
}
function Read-List([int]$message,[int]$w=0,[int]$l=0) {
    [LabNative]::ListValue($lv,$app.Id,$message,$w,$l)
}
$lv=Get-FileView $panels[2]
Test-That ((Read-List 0x1004) -gt 0) 'native references'
$lv=Get-FileView $p
Test-That ((Read-List 0x1004) -eq 1) 'native mapped folder'
Send-Panel $lv 0x200 $x ([int](22*$unit))
Save-Panel $p 'hover'
Send-Panel $lv 0x2a3 0 0
Invoke-PanelClick $lv $x ([int](22*$unit))
$null=Sync-Frame
Test-That ((Read-List 0x1032) -eq 1) 'native mouse selection'
Save-Panel $p 'selected-folder'
$startView=Sync-Frame
Record-Event "renderer=$($startView.view) draws=$($startView.draws) failures=$($startView.errors)"
Send-Panel $lv 0x200 $x ([int](22*$unit))
Save-Panel $p 'selected-hover'
Send-Panel $lv 0x2a3 0 0
Send-ListKey $lv 0x75
Save-Panel $p 'alternate'
$otherView=Sync-Frame
Test-That (($Renderer -eq 'd2d') -eq ($startView.view -eq 'Direct2D')) 'requested renderer active'
foreach ($mode in $startView,$otherView) {
    Test-That ($mode.errors -eq 0 -and (($mode.view -eq 'Direct2D') -eq ($mode.draws -gt 0))) "rendered $($mode.view) without fallback"
}
Test-That ($otherView.view -ne $startView.view -and (Read-List 0x1032) -eq 1) 'switch keeps the selected folder'
Send-ListKey $lv 0x75
Test-That ((Sync-Frame).view -eq $startView.view) 'F6 returns to the opening renderer'
Invoke-PanelClick $lv $x ([int](22*$unit)) 0x203
Wait-Count ($base+3)
foreach ($folder in '2026 秋季学期','PomDesk','参考资料','Workspace') {
    $null=New-Item -ItemType Directory -Path (Join-Path $child $folder)
}
foreach ($sampleName in '项目计划与界面设计评审会议记录（第十二次修订稿）.pdf','Release Notes.md','settings.json','素材.zip') {
    [IO.File]::WriteAllText((Join-Path $child $sampleName),'lab')
}
Wait-Count ($base+11)
Invoke-PanelClick $lv ([int](114*$unit)) ([int](22*$unit))
Send-Panel $lv 0x200 ([int](190*$unit)) ([int](22*$unit))
Measure-FilePaint 4
Save-Panel $p 'scene'
Send-Panel $lv 0x2a3 0 0
Invoke-PanelClick $lv $blankX ([int](244*$unit)) 0x203
Wait-Count $base
foreach ($n in 1..60) {
    [IO.File]::WriteAllText((Join-Path $tree ('测试-{0:D2}.txt' -f $n)),"sample-$n")
}
Wait-Count ($base+60)
Send-ListKey $lv 0x24
Send-ListKey $lv 0x27
Test-That ((Read-List 0x100c -1 1) -eq 1) 'native Home and Right'
Send-ListKey $lv 0x23
Wait-Count ($base+60)
Test-That ((Read-List 0x100c -1 2) -eq 60) 'native End selection'
Save-Panel $p 'native-end'
foreach ($n in 1..10) {Send-ListKey $lv 0x75}
Save-Panel $p 'switched-end'
Test-That ((Sync-Frame).errors -eq 0 -and (Read-List 0x100c -1 2) -eq 60 -and
    (Get-FileHash "$OutDir/native-end.png").Hash -eq (Get-FileHash "$OutDir/switched-end.png").Hash) 'ten switches preserve the scrolled view pixel for pixel'
if (![LabNative]::Send($lv,$app.Id,0x100,0x5d)) {throw 'Control changed'}
$reply=Read-Reply $script:app 10000
Test-That ($reply.StartsWith('SHELL ') -and $reply.Contains('copy')) 'native menu key after scrolling'
[IO.File]::WriteAllText("$tree/000.txt","inserted")
Wait-Count ($base+61)
Test-That ((Read-List 0x100c -1 2) -eq 61 -and (Read-List 0x100c -1 1) -eq 61) 'focus and selection follow the file after an insertion'
Send-ListKey $lv 0x71
$edit=Read-List 0x1018
Test-That ($edit -ne 0) 'F2 starts native edit'
Test-That ([LabNative]::SetLabel($edit,$app.Id,'取消.txt')) 'type temporary label'
Send-ListKey $edit 0x1b
Test-That ((Read-List 0x1018) -eq 0 -and !(Test-Path "$tree/取消.txt")) 'Escape cancels label edit'
Test-That ((Read-List 0x100c -1 1) -eq 61) 'focus after Escape'
Send-ListKey $lv 0x71
$edit=Read-List 0x1018
Test-That ($edit -ne 0) 'F2 reopens native edit'
Test-That ([LabNative]::SetLabel($edit,$app.Id,'已重命名.txt')) 'enter new label'
Send-ListKey $edit 0x0d
Test-That ((Read-List 0x1018) -eq 0) 'Enter ends label editing'
foreach ($i in 1..24) {
    if (Test-Path -LiteralPath "$tree/已重命名.txt") {break}
    Start-Sleep -Milliseconds 90
}
Wait-Count ($base+61)
Test-That ([IO.File]::ReadAllText("$tree/已重命名.txt") -eq 'sample-60' -and !(Test-Path "$tree/测试-60.txt")) 'native edit renames the intended lab file through Shell'
