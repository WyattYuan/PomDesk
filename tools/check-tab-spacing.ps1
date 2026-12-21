#Requires -Version 7.0
[CmdletBinding()]
param(
    [string]$BinDir = 'release/v1.0.13',
    [string]$OutDir = 'evidence/v1.0.13/tabs/after'
)
$ErrorActionPreference = 'Stop'
$root = Split-Path $PSScriptRoot -Parent
$Name = 'edge-' + [guid]::NewGuid().ToString('N')
$stage = Join-Path $root "target/$Name"
$exe = Join-Path $stage 'PomDesk.exe'
$profileDir = Join-Path $stage "lab/$Name"
$Offscreen = $true
$Renderer = 'd2d'
$OutDir = [IO.Directory]::CreateDirectory([IO.Path]::GetFullPath($OutDir,$root)).FullName
$log = Join-Path $OutDir 'tabs.log'
$script:app = $null
$script:hub = 0
. (Join-Path $PSScriptRoot 'desktop-fixture.ps1')

function New-TabSample {
    $icons = [IO.Directory]::CreateDirectory("$profileDir/快捷方式").FullName
    $empty = [IO.Directory]::CreateDirectory("$profileDir/空目录").FullName
    # Filled squares make the native icon boundary measurable without relying on installed apps.
    $names = '画板','便笺','日历','邮件','阅读','相册','音乐','浏览','终端','文档','收藏','时钟','计算'
    $colors = '316FDB','19886B','D04A48','1F86DE','E28922','6651BE','D83679','0387B5','121418','2775DA','D19211','414757','56804B'
    $image = [Drawing.Bitmap]::new(256,256)
    $g = [Drawing.Graphics]::FromImage($image)
    $font = [Drawing.Font]::new('Segoe UI',88,[Drawing.FontStyle]::Bold)
    try {
        $g.TextRenderingHint = [Drawing.Text.TextRenderingHint]::AntiAliasGridFit
        for ($i=0; $i -lt $names.Count; $i++) {
            $g.Clear([Drawing.ColorTranslator]::FromHtml('#' + $colors[$i]))
            $glyph = [string][char](65+$i)
            $size = $g.MeasureString($glyph,$font)
            $g.DrawString($glyph,$font,[Drawing.Brushes]::White,([single](256-$size.Width)/2),([single](256-$size.Height)/2))
            $png = [IO.MemoryStream]::new()
            try {
                $image.Save($png,[Drawing.Imaging.ImageFormat]::Png)
                $stream = [IO.File]::Create("$icons/$('{0:D2}' -f ($i+1)) $($names[$i]).ico")
                try {
                    $stream.Write([byte[]](0,0,1,0,1,0,0,0,0,0,1,0,32,0))
                    $stream.Write([BitConverter]::GetBytes([int]$png.Length))
                    $stream.Write([BitConverter]::GetBytes(22))
                    $png.WriteTo($stream)
                } finally { $stream.Dispose() }
            } finally { $png.Dispose() }
        }
    } finally { $font.Dispose(); $g.Dispose(); $image.Dispose() }
    $tabs = @(foreach ($title in '其它','压缩','图片','文档','目录') { @{title=$title;content=@{Folder=$empty}} })
    $tabs += @{title='快捷方式';content=@{Folder=$icons}}
    $group = @{id=1;folded=$false;rect=@{display='';x=757;y=8;w=774;h=300};active=5;tabs=$tabs}
    @{version=1;app=(Get-Item -LiteralPath $exe).VersionInfo.ProductVersion;layout=@{groups=@($group)}} |
        ConvertTo-Json -Depth 10 | Set-Content -LiteralPath "$profileDir/layout.json" -Encoding utf8NoBOM
    '{"defaults":{"icon_size":55,"folder_icon":false},"snap":false,"hotkey":false,"rules":{"startup":false,"realtime":false}}' |
        Set-Content -LiteralPath "$profileDir/settings.json" -Encoding utf8NoBOM
}
# Sample the gap just to the right of the last icon, inside its selection bounds.
function Get-TilePixel([string]$frame,[int]$x,[int]$y) {
    $image=[Drawing.Bitmap]::new((Join-Path $OutDir "$frame.png"))
    try { $image.GetPixel($x,$y) } finally { $image.Dispose() }
}

function Test-TabSpacing($screen,[string]$label) {
    $panel=$panels[1]
    $r=Get-FrameRect $panel
    $s=$screen.dpi/96
    $w=$r.r-$r.l
    $list=[LabNative]::FindWindowExW($panel,0,'SysListView32','文件')
    Test-That ($list -and ![LabNative]::IsWindowVisible($panel) -and [LabNative]::Owner($list) -eq $app.Id) 'isolated hidden native list'
    $bounds=Get-FrameRect $list
    $gap=$bounds.t-$r.t-[int](60*$s)
    Record-Event "sample=$label dpi=$($screen.dpi) width=$w list_top=$($bounds.t-$r.t) gap_px=$gap"
    $expected = (Get-Item -LiteralPath $exe).VersionInfo.ProductVersion -eq '1.0.1' ? 0 : [int](6*$s)
    Test-That ($gap -eq $expected) 'file viewport starts below active underline'
    Wait-Count 13
    Save-Panel $panel "$label-rest"
    $x=[int](($bounds.r-$bounds.l)*8.5/9)
    $y=[int](20*$s)
    $sampleX=$w-[int](13*$s)
    $row=$bounds.t-$r.t+$y
    $rest=Get-TilePixel "$label-rest" $sampleX $row
    # If the hidden list already processed a synthetic leave, queue a fresh move.
    $attempt=0
    do {
        $attempt++
        Save-Panel $panel "$label-hover" -HoverList $list -HoverPoint ([LabNative]::Mouse($x,$y))
        $hover=Get-TilePixel "$label-hover" $sampleX $row
    } while ($hover.ToArgb() -eq $rest.ToArgb() -and $attempt -lt 3)
    Test-That ($hover.ToArgb() -ne $rest.ToArgb()) "last tile gains a hover background (capture $attempt)"
    Send-Panel $list 0x2a3 0 0
    Invoke-PanelClick $list $x $y
    $null=Sync-Frame
    $selected=[LabNative]::ListValue($list,$app.Id,0x100c,-1,2)
    Test-That ($selected -eq 8) 'rightmost icon in row one remains selectable'
    Save-Panel $panel "$label-selected"
    $active=Get-TilePixel "$label-selected" $sampleX $row
    Test-That ($active.ToArgb() -notin $rest.ToArgb(),$hover.ToArgb()) 'selection is distinct from rest and hover'
    Invoke-PanelClick $panel ([int]($w*4.5/6)) ([int](45*$s))
    Wait-Layout {param($v) $v.groups[0].active -eq 4} 'switch to adjacent tab'
    Invoke-PanelClick $panel ([int]($w*5.5/6)) ([int](45*$s))
    Wait-Layout {param($v) $v.groups[0].active -eq 5} 'switch back to shortcut tab'
    Wait-Count 13
}
try {
    $null=New-Item -ItemType Directory -Path $stage
    $owned=$true
    $null=[IO.Directory]::CreateDirectory("$profileDir/desktop")
    Copy-Item -LiteralPath (Join-Path ([IO.Path]::GetFullPath($BinDir,$root)) 'PomDesk.exe') -Destination $exe
    Set-Content -LiteralPath $log -Value "$(Get-Date -Format o) sha256=$((Get-FileHash $exe).Hash)"
    New-TabSample
    Start-Trial
    Test-TabSpacing $screens[0] 'primary'
    if ($screens.Count -gt 1) {
        $second=$screens[1]
        $state=Read-Layout
        $start=Get-FrameRect $panels[1]
        $u=$screens[0].dpi/96
        Invoke-PanelDrag $panels[1] (130*$u) (14*$u) ($second.x+310-$start.l) ($second.y+125-$start.t)
        Wait-Layout {param($v) $v.groups[0].rect.display -ne $state.groups[0].rect.display} 'cross monitor drag'
        Test-TabSpacing $second 'secondary'
    }
} finally {
    try { Stop-Trial } finally {
        $null=[LabNative]::SetThreadDpiAwarenessContext($prev)
        if ($owned -and $Name -match '^edge-[a-f0-9]{32}$' -and
            (Resolve-Path -LiteralPath $stage).ProviderPath -eq [IO.Path]::GetFullPath("$root/target/$Name")) {
            Remove-Item -LiteralPath $stage -Recurse -Force
        }
    }
}
