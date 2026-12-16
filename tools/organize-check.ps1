$group=(Read-Layout).groups[1]
foreach($pair in @{'资料'='目录';'网址.url'='快捷方式';'备份.zip'='压缩';'日程.txt'='文档';'插图.png'='图片';'样例.bin'='其它'}.GetEnumerator()){
    $tab=$group.tabs|Where-Object title -eq $pair.Value
    Test-That ($tab.content.Links -contains (Join-Path $testDesktop $pair.Key)) "sorted $($pair.Key) -> $($pair.Value)"
}
$sample=Join-Path $testDesktop '新增.txt'
$renamed=Join-Path $testDesktop '新增.jpg'
[IO.File]::WriteAllText($sample,'new document')
Wait-Layout {param($s) $s.groups[1].tabs[4].content.Links -contains $sample} 'watch new'
[IO.File]::Move($sample,$renamed)
Wait-Layout {param($s) $s.groups[1].tabs[2].content.Links -contains $renamed -and $s.groups[1].tabs[4].content.Links -notcontains $sample} 'rename recategorized'
[IO.File]::WriteAllText($sample,'second document')
Wait-Layout {param($s) $s.groups[1].tabs[4].content.Links -contains $sample} 'recreated at same path'
Test-That ([IO.File]::ReadAllText($renamed) -eq 'new document') 'renamed sample intact'
Stop-Trial
$tree=Join-Path $profileDir '映射根目录'
$child=Join-Path $tree '子目录'
$null=New-Item -ItemType Directory -Force -Path "$child/设计","$child/发布"
[IO.File]::WriteAllText("$child/试用说明.txt",'read only')
[IO.File]::WriteAllText("$child/版本记录.md",'history')
$file=Join-Path $profileDir 'layout.json'
$data=Get-Content -Raw -LiteralPath $file | ConvertFrom-Json
$data.layout.groups[3].tabs[0]=[pscustomobject]@{title='映射根目录';content=@{Folder=$tree}}
$data.layout.groups[1].active=4
$data | ConvertTo-Json -Depth 20 -Compress | Set-Content -LiteralPath $file -Encoding utf8NoBOM
@{defaults=@{icon_size=48};boxes=@{'2'=@{icon_size=64;locked=$true;opacity=32;radius=6;sort=$true}}}|ConvertTo-Json -Depth 6 | Set-Content -LiteralPath (Join-Path $profileDir 'settings.json') -Encoding utf8NoBOM
Start-Trial
$p=$panels[4]
$unit=$screens[0].dpi/96
$base=(Sync-Frame).paths
if ($Offscreen) {
    Test-That (![LabNative]::IsWindowVisible($p)) 'hidden host'
}
$locked=Get-FrameRect $panels[2]
Invoke-PanelDrag $panels[2] 160 25 30 90
$null=Sync-Frame
Test-That ((Get-FrameRect $panels[2]).l -eq $locked.l) 'locked box stays put'
Save-Panel $panels[2] 'documents'
Save-Panel $p 'root'
$x=[int](38*$unit);$y=[int](56*$unit)
Invoke-PanelClick $p $x $y
Invoke-PanelClick $p $x $y 0x203
Wait-Count ($base+3)
Save-Panel $p 'nested'
if ($Offscreen) {
    function Test-ShellMenu([long]$panel,[int]$px,[int]$py,[string]$kind){
        Send-Panel $panel 0x205 $px $py
        $reply=Read-Reply $script:app 10000
        Test-That ($reply.StartsWith('SHELL ')) "$kind uses a Shell item menu"
        $verbs=$reply.Substring(6).Split(',')
        Record-Event "$kind verbs=$($verbs -join ',')"
        foreach($verb in 'copy','cut','rename','delete','properties'){
            Test-That ($verbs -contains $verb) "$kind offers $verb"
        }
    }
    Test-ShellMenu $panels[2] ([int](45*$unit)) ([int](100*$unit)) 'link'
    Test-ShellMenu $p $x $y 'folder'
    Test-ShellMenu $p ([int](273*$unit)) $y 'mapped-file'
    $blankX=[int](214*$unit)
    $blankY=[int](177*$unit)
    Invoke-PanelClick $p $x $y
    Invoke-PanelClick $p $x $y 0x203
    Wait-Count ($base-1)
    Invoke-PanelClick $p $blankX $blankY 0x203
    Wait-Count ($base+3)
    Record-Event 'PASS blank double click returns from grandchild to child'
    Invoke-PanelClick $p $blankX $blankY 0x203
    Wait-Count $base
    Invoke-PanelClick $p $blankX $blankY 0x203
    Test-That ([LabNative]::Send($script:hub,$app.Id,0x800d,72)) 'root gesture processed'
    $reply=Read-Reply $script:app 3000
    Test-That ($reply.StartsWith('SYNC seq=72 ')) 'no external open at the mapped root'
    Wait-Count $base
    Send-Panel $p 0x20c 0 0 131072
    Wait-Count ($base+3)
    Record-Event 'PASS mapped root unchanged and forward history retained'
    $a=$panels[1]
    $tx=[int](115*$unit)
    $ty=[int](14*$unit)
    Send-Panel $a 0x201 $tx $ty 1
    Send-Panel $a 0x200 ($tx-4) $ty 1
    $null=Sync-Frame
    $guide=[LabNative]::FindWindowExW($script:hub,0,'PomDesk.Box.1','PomDesk Drag')
    Test-That ($guide -ne 0 -and ![LabNative]::IsWindowEnabled($guide)) 'input-transparent alignment guide created'
    Send-Panel $a 0x202 ($tx-4) $ty
    $null=Sync-Frame
    Test-That (![LabNative]::IsWindow($guide)) 'guide removed on release'
    Test-That ((Get-FrameRect $a).r -eq $locked.l) 'snapped to neighbor edge'
}
Test-That ((Read-Layout).groups[3].tabs[0].content.Folder -eq $tree) 'navigation leaves root unchanged'
$boxRect=Get-FrameRect $p
# The three-character folder caption and its icons form a centered group.
$backX=[int](($boxRect.r-$boxRect.l)/2-30*$unit)
if ($Offscreen) {
    Send-Panel $p 0x200 $backX ([int](16*$unit))
    Save-Panel $p 'nested-hover'
    Send-Panel $p 0x2a3 0 0
}
Invoke-PanelClick $p $backX ([int](16*$unit))
Wait-Count $base
Send-Panel $p 0x20c 0 0 131072
Wait-Count ($base+3)
Send-Panel $p 0x20c 0 0 65536
Wait-Count $base
Test-That ([IO.File]::ReadAllText("$child/版本记录.md") -eq 'history') 'mapped example unchanged'
if ($Offscreen) { . (Join-Path $PSScriptRoot 'listview-check.ps1') }
