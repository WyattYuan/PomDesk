function Record-Event($line) {Add-Content -LiteralPath $log -Value $line; Write-Host $line}

function Read-DesktopSignature {
    $items = foreach ($kind in 'DesktopDirectory','CommonDesktopDirectory') {
        $dir = [Environment]::GetFolderPath([Environment+SpecialFolder]$kind)
        if (!$dir) {throw "Missing $kind"}
        Get-ChildItem -LiteralPath $dir -Force -ErrorAction Stop | ForEach-Object {
            "$kind|$($_.Name)|$($_.Length)|$($_.LastWriteTimeUtc.Ticks)|$($_.Attributes)"
        }
    }
    $bytes = [Text.Encoding]::UTF8.GetBytes((($items | Sort-Object) -join [char]10))
    $hash = [Security.Cryptography.SHA256]::Create()
    try {
        "desktop_top_entries=$($items.Count) metadata_sha256=$([BitConverter]::ToString($hash.ComputeHash($bytes)).Replace('-',''))"
    } finally { $hash.Dispose() }
}
Add-Type -AssemblyName System.Drawing
if (!('LabNative' -as [type])) { Add-Type -Path (Join-Path $PSScriptRoot 'LabNative.cs') }

$prev=[LabNative]::SetThreadDpiAwarenessContext(-4)

function Read-Reply($p,[int]$timeout=14000) {
    $line=$p.StandardOutput.ReadLineAsync()
    if (!$line.Wait($timeout)) {throw "No reply $($p.Id)"}
    if (!$line.Result) {throw "Exited $($p.Id) $($p.StandardError.ReadToEnd())"}
    return $line.Result
}

function Get-FrameRect([long]$h) {
    $r=New-Object LabNative+Rect
    if (![LabNative]::GetWindowRect($h,[ref]$r)) {throw "Window missing $h"}
    return $r
}

function Invoke-SampleDrop([long]$h, [int]$x, [int]$y, [string]$path, [switch]$MoveOnly) {
    if ([LabNative]::Owner($h) -ne $script:app.Id -or [LabNative]::HasHeldKey()) {
        throw 'Drop target changed or input in progress'
    }
    $r = Get-FrameRect $h
    $prior = [LabNative]::Pointer()
    $si = [Diagnostics.ProcessStartInfo]::new((Join-Path $root 'target/v0.2/release/examples/send_drop.exe'))
    $si.UseShellExecute = $false
    $si.CreateNoWindow = $true
    $si.WindowStyle = 'Hidden'
    $si.RedirectStandardOutput = $true
    $si.RedirectStandardError = $true
    foreach ($arg in $h,$x,$y,$path) { $si.ArgumentList.Add([string]$arg) }
    if ($MoveOnly) { $si.ArgumentList.Add('move-only') }
    $source = [Diagnostics.Process]::Start($si)
    try {
        if (!$source.WaitForExit(1800)) {
            $source.Kill()
            $null = $source.WaitForExit(500)
            [LabNative]::RestoreTestPointer($prior, ($r.l+$x), ($r.t+$y))
            if ($source.HasExited) { Record-Event "source trace=$($source.StandardError.ReadToEnd().Trim())" }
            throw 'OLE source timed out'
        }
        Record-Event "OLE $($source.StandardOutput.ReadToEnd().Trim())"
        if ($source.ExitCode) { throw $source.StandardError.ReadToEnd() }
    } finally { $source.Dispose() }
}

function Test-That($value,$desc) {if (!$value) {throw "FAIL $desc"};Record-Event "PASS $desc"}

function Send-Panel([long]$h,[int]$msg,[int]$x,[int]$y,[int]$w=0) {
    if (![LabNative]::Send($h,$script:app.Id,$msg,$w,[LabNative]::Mouse($x,$y))) {throw 'window id changed'}
}

function Invoke-PanelClick([long]$h,[int]$x,[int]$y,[int]$msg=0x201) {
    Send-Panel $h $msg $x $y 1
    Send-Panel $h 0x202 $x $y
}

function Invoke-PanelDrag([long]$h,[int]$x,[int]$y,[int]$dx,[int]$dy) {
    Send-Panel $h 0x201 $x $y 1
    Send-Panel $h 0x200 $dx $dy 1
    Send-Panel $h 0x202 $dx $dy
}

function Read-Layout {
    $path=Join-Path $profileDir 'layout.json'
    $text=[IO.File]::ReadAllText($path)
    ($text|ConvertFrom-Json).layout
}

function Wait-Layout([scriptblock]$predicate,[string]$desc,[int]$timeout=4000) {
    $timer=[Diagnostics.Stopwatch]::StartNew()
    do{
        Start-Sleep -Milliseconds 35
        if ($script:app.HasExited) {throw "app exited $($script:app.StandardError.ReadToEnd())"}
        $observed=Read-Layout
        if ((& $predicate $observed)) {Record-Event "PASS $desc";return}
    }while ($timer.ElapsedMilliseconds -lt $timeout)
    throw "Timeout $desc"
}

function Start-Trial {
    $si=[Diagnostics.ProcessStartInfo]::new($exe,"--lab $Name --view $Renderer")
    $si.UseShellExecute=$false
    if($Offscreen){$si.Environment['POMDESK_OFFSCREEN']='1'}
    $si.CreateNoWindow=$true
    $si.WindowStyle=[Diagnostics.ProcessWindowStyle]::Hidden
    $si.RedirectStandardOutput=$true
    $si.RedirectStandardError=$true
    $timer=[Diagnostics.Stopwatch]::StartNew()
    $script:app=[Diagnostics.Process]::Start($si)
    $p=$script:app
    $line=Read-Reply $p
    $first=$timer.Elapsed.TotalMilliseconds
    if ($line -notmatch '^READY hwnd=(\d+) groups=(\d+) screens=(\d+) tray=(\w+) first_us=(\d+)') {throw "unknown header $line"}
    $script:hub=[long]$Matches[1];$count=[int]$Matches[2];$monitors=[int]$Matches[3]
    $script:screens=@()
    $script:panels=@{}
    $info=@($line)
    foreach ($i in 1..$monitors) {
        $s=Read-Reply $p;$info+=$s
        if ($s -notmatch 'index=(\d+) left=(-?\d+) top=(-?\d+) w=(\d+) h=(\d+) dpi=(\d+)') {throw $s}
        $script:screens+=[pscustomobject]@{x=[int]$Matches[2];y=[int]$Matches[3];w=[int]$Matches[4];h=[int]$Matches[5];dpi=[int]$Matches[6]}
    }
    for ($i=0;$i -lt $count;$i++) {
        $row=Read-Reply $p;$info+=$row
        if ($row -notmatch '^PANEL id=(\d+) hwnd=(\d+) ') {throw $row}
        $script:panels[[int]$Matches[1]]=[long]$Matches[2]
    }
    do{$settled=Read-Reply $p; $info+=$settled}while (!$settled.StartsWith("SETTLED "))
    $loaded=$timer.Elapsed.TotalMilliseconds
    $script:startup=[pscustomobject]@{pid=$p.Id;first_ms=[math]::Round($first,2);settled_ms=[math]::Round($loaded,2)}
    Record-Event "process=$($p.Id) first_ms=$($script:startup.first_ms) settled_ms=$($script:startup.settled_ms)"
    foreach ($row in $info) {Record-Event $row}
    if ([LabNative]::Owner($script:hub) -ne $p.Id) {throw 'Wrong coordinator process'}
}

function Stop-Trial{
    $p=$script:app
    if (!$p) {return}
    if (!$p.HasExited) {
        if ($script:hub) {
            $dlg=[LabNative]::OwnedWindow('#32770',$p.Id)
            if ($dlg -ne 0) {Record-Event "closing dialog";$null=[LabNative]::Send($dlg.ToInt64(),$p.Id,0x111,2);Start-Sleep -Milliseconds 80}
            if ([LabNative]::OwnedWindow('#32768',$p.Id) -ne 0) {Record-Event "closing popup";$null=[LabNative]::Send($script:hub,$p.Id,0x1f,0);Start-Sleep -Milliseconds 80}
            $null=[LabNative]::Send($script:hub,$p.Id,0x10,0)}
        if (!$p.WaitForExit(3500)) {$p.Kill();throw 'Shutdown timeout'}
    }
    $status=$p.ExitCode
    $err=$p.StandardError.ReadToEnd()
    $script:app=$null
    $p.Dispose()
    if ($status -ne 0) {throw "exit=$status $err"}
}

# WindowFromPoint can return the embedded list instead of the panel itself.
function Test-PanelHit([long]$panel,[IntPtr]$hit) {
    return $hit.ToInt64() -eq $panel -or
        ([LabNative]::GetParent($hit).ToInt64() -eq $panel -and [LabNative]::Owner($hit) -eq $script:app.Id)
}

function Save-Panel([long]$h,$filename,[switch]$Visible,[long]$HoverList=0,[int]$HoverPoint=0) {
    $r=Get-FrameRect $h
    $w=$r.r-$r.l;$height=$r.b-$r.t
    if ($Visible) {
        $padding=9
        $w-=2*$padding;$height-=2*$padding
        foreach ($dx in 0,([int]($w/2)),($w-1)) {foreach ($dy in 0,([int]($height/2)),($height-1)) {
                $xx=$r.l+$padding+$dx;$yy=$r.t+$padding+$dy;$actual=[LabNative]::WindowFromPoint([LabNative]::Pack($xx,$yy))
                if (!(Test-PanelHit $h $actual)) {Record-Event "occluded=$filename pt=$xx,$yy expected=$h actual=$([LabNative]::Describe($actual))";throw "covered: $filename"}
        }}
    }
    if($Offscreen){
        $id=$script:panels.Keys | Where-Object { $script:panels[$_] -eq $h }
        if ($HoverList) {
            if (![LabNative]::CaptureHover($HoverList,$HoverPoint,$script:hub,$script:app.Id,71,$id)) {throw 'hover capture failed'}
            $null=Receive-Frame 71
        } else { $null=Sync-Frame 71 $id }
        $source=Join-Path $profileDir 'panel.bgra'
        $bytes=[IO.File]::ReadAllBytes($source)
        if($bytes.Length -ne $w*$height*4){throw 'Frame size mismatch'}
        $format=[Drawing.Imaging.PixelFormat]::Format32bppRgb
        $panelImage=[Drawing.Bitmap]::new($w,$height,$format)
        try{
            $data=$panelImage.LockBits([Drawing.Rectangle]::new(0,0,$w,$height),[Drawing.Imaging.ImageLockMode]::WriteOnly,$format)
            try{[Runtime.InteropServices.Marshal]::Copy($bytes,0,$data.Scan0,$bytes.Length)}finally{$panelImage.UnlockBits($data)}
            if($panelImage.GetPixel([int]($w/2),[int]($height/2)).ToArgb() -eq [Drawing.Color]::Black.ToArgb() -and $panelImage.GetPixel(12,12).ToArgb() -eq [Drawing.Color]::Black.ToArgb()){throw "Empty rendering for $filename"}
            $panelImage.Save((Join-Path $OutDir "$filename.png"),[Drawing.Imaging.ImageFormat]::Png)
            Record-Event "saved=$filename framebuffer=true w=$w h=$height"
        }finally{$panelImage.Dispose()}
        return
    }
    $bmp=[Drawing.Bitmap]::new($w,$height,[Drawing.Imaging.PixelFormat]::Format24bppRgb)
    $g=[Drawing.Graphics]::FromImage($bmp)
    try {
        if ($Visible) {$g.CopyFromScreen(($r.l+$padding),($r.t+$padding),0,0,$bmp.Size)} else {
            $dc=$g.GetHdc()
            try {if (![LabNative]::PrintWindow($h,$dc,2)) {throw "PrintWindow failed"}} finally {$g.ReleaseHdc($dc)}
        }
        $g.Flush()
        if($bmp.GetPixel([int]($w/2),[int]($height/2)).ToArgb() -eq [Drawing.Color]::Black.ToArgb() -and $bmp.GetPixel(12,12).ToArgb() -eq [Drawing.Color]::Black.ToArgb()){throw "Empty rendering for $filename"}
        $bmp.Save((Join-Path $OutDir "$filename.png"),[Drawing.Imaging.ImageFormat]::Png)
        Record-Event "saved=$filename screen=$Visible w=$w h=$height"
    } finally {$g.Dispose();$bmp.Dispose()}
}

function Find-Owned([string]$class,[int]$timeout=3000,[long]$except=0) {
    $timer=[Diagnostics.Stopwatch]::StartNew()
    do{
        Start-Sleep -Milliseconds 40
        $h=[LabNative]::OwnedWindow($class,$script:app.Id,$except)
        if ($h -ne 0) {return $h.ToInt64()}
    }while ($timer.ElapsedMilliseconds -lt $timeout)
    throw "No owned $class"
}

function Invoke-Menu([long]$h,[int]$x,[int]$y,[string]$label) {
    Send-Panel $h 0x205 $x $y
    $popup=Find-Owned '#32768'
    if ($label -in '新建标签…','标签左移','撤销上次布局更改','添加文件引用…','在资源管理器打开当前目录') {
        Select-PopupItem $popup '整理盒子' 39
        $popup=Find-Owned '#32768' 3000 $popup
    }
    Select-PopupItem $popup $label 13
}

function Select-PopupItem([long]$popup,[string]$label,[int]$key) {
    $items=[LabNative]::Choices($popup,$script:app.Id)
    $idx=[Array]::IndexOf($items,$label)
    if ($idx -lt 0) {throw "Menu item missing: $label. Options=$($items -join ',')"}
    Record-Event "menu_count=$($items.Count) choose=$label"
    for ($j=0;$j -le $items.Count;$j++) {
        $active=[LabNative]::Selection($popup,$script:app.Id)
        if ($active -eq $idx) {
            if (![LabNative]::Send($script:hub,$script:app.Id,0x100,$key)) {throw 'menu activation failed'}
            return
        }
        if (![LabNative]::Send($script:hub,$script:app.Id,0x100,40)) {throw 'menu navigation failed'}
        Start-Sleep -Milliseconds 37
    }
    throw "selection failed active=$active idx=$idx"
}

function Submit-Name([string]$text) {
    $dialog=Find-Owned '#32770'
    if (![LabNative]::Send($script:hub,$script:app.Id,0x800d,55)) {throw 'coordinator lost'}
    Start-Sleep -Milliseconds 150
    Record-Event "dialog=$([LabNative]::Title($dialog,$script:app.Id)) edit=$([LabNative]::GetDlgItem($dialog,103))"
    if (![LabNative]::Edit($dialog,$script:app.Id,$text)) {throw 'cannot set name'}
    if (![LabNative]::Send($dialog,$script:app.Id,0x111,1)) {throw 'dialog lost'}
    do{$line=Read-Reply $script:app 4000}while (!$line.StartsWith('SYNC seq=55 '))
    Record-Event 'PASS deferred signal during modal dialog'
}

function Submit-Path([string]$title,[string]$path) {
    $dialog=Find-Owned '#32770' 7500
    Start-Sleep -Milliseconds 420
    Test-That ([LabNative]::Title($dialog,$script:app.Id) -eq $title) 'native picker title'
    if (![LabNative]::Pick($dialog,$script:app.Id,$path)) {throw 'file name field unavailable'}
    Start-Sleep -Milliseconds 120
    $ok=[LabNative]::GetDlgItem($dialog,1)
    if (![LabNative]::Send($ok,$script:app.Id,0xf5,0)) {throw 'picker lost'}
}

function Measure-FilePaint([int]$id) {
    if (!$Offscreen -or ![LabNative]::Send($script:hub,$script:app.Id,0x800d,$id,-1)) {throw 'Cannot measure offscreen view'}
    $line=Read-Reply $script:app
    Record-Event $line
    if ($line -notmatch "^PAINT panel=$id first_us=(\d+) median_us=(\d+) p95_us=(\d+) draws=(\d+) errors=0(?: backend=\w+)?$") {throw "Unexpected paint result $line"}
    $draws=[int]$Matches[4]
    $line=Read-Reply $script:app
    if (!$line.StartsWith("SYNC seq=$id ")) {throw "Bad paint barrier $line"}
    if ($Renderer -eq 'native' -and $draws) {throw 'Native mode used Direct2D'}
    if ($Renderer -eq 'd2d' -and $Test -eq 'organize') {
        # The first WM_PRINT can also cause a pending hover invalidation.
        Test-That ($draws -ge 41*12) 'Direct2D composites cover at least 12 items x 41 passes'
    }
}

function Sync-Frame([int]$seq=1,[int]$capture=0) {
    if (![LabNative]::Send($script:hub,$script:app.Id,0x800d,$seq,$capture)) {throw 'sync error'}
    Receive-Frame $seq
}

function Receive-Frame([int]$seq) {
    do{
        $reply=Read-Reply $script:app 4500
    }while (!$reply.StartsWith("SYNC seq=$seq "))
    if ($reply -notmatch 'boxes=(\d+) icons=(\d+) paths=(\d+) busy=(true|false) (?:renderer=\w+ )?view=(\w+) d2d_draws=(\d+) errors=(\d+)') {throw "Bad sync: $reply"}
    [pscustomobject]@{boxes=[int]$Matches[1];icons=[int]$Matches[2];paths=[int]$Matches[3];busy=$Matches[4] -eq 'true';view=$Matches[5];draws=[long]$Matches[6];errors=[int]$Matches[7]}
}

function Wait-Count([int]$count) {
    $timer=[diagnostics.stopwatch]::StartNew()
    do{
        Start-Sleep -Milliseconds 85
        $actual=Sync-Frame
        if ($actual.paths -eq $count -and !$actual.busy) {Record-Event "PASS files=$count detected_ms=$($timer.ElapsedMilliseconds)";return}
    }while ($timer.ElapsedMilliseconds -lt 6000)
    throw "Count $count, got $actual"
}

function Test-BoxCommands {
    foreach($mode in 'tray','group','single'){
        if($mode -eq 'tray'){$null=[LabNative]::Send($hub,$app.Id,0x8002,1,0x205)}
        else { $panel=if($mode -eq 'single'){$panels[1]}else{$panels[2]}; Send-Panel $panel 0x205 240 22 }
        $popup=Find-Owned '#32768'
        Start-Sleep -Milliseconds 225
        $labels=[LabNative]::Choices($popup,$app.Id) -join '|'
        Record-Event "$mode $labels"
        if ($mode -eq 'tray' -and $labels -ne '整理桌面|收纳桌面文件|设置中心|退出'){throw 'Tray contents'}
        $Offscreen=$false # PrintWindow captures only the popup HWND.
        Save-Panel $popup $mode
        if ($mode -eq 'group'){
            $bitmap=[Drawing.Bitmap]::new((Join-Path $OutDir 'group.png'))
            try {
                $colored=0
                for($x=0;$x -lt [int]($bitmap.Width/5);$x++){
                    for($y=0;$y -lt $bitmap.Height;$y++){
                        $p=$bitmap.GetPixel($x,$y)
                        if($p.B-$p.R -gt 40){$colored++}
                    }
                }
                if($colored -lt 40){throw 'Menu icons are missing'}
                Record-Event "PASS colored menu pixels=$colored"
            } finally {$bitmap.Dispose()}
            Select-PopupItem $popup '整理盒子' 39
            $sub=Find-Owned '#32768' 3000 $popup
            Start-Sleep -Milliseconds 200
            Record-Event ([LabNative]::Choices($sub,$app.Id) -join '|')
            Save-Panel $sub 'organize-menu'
        }
        $null=[LabNative]::Send($hub,$app.Id,0x1f,0)
        Start-Sleep -Milliseconds 200
    }
    $h=$panels[2]
    foreach ($nameOfAction in '锁定','解锁'){
        Invoke-Menu $h 240 22 $nameOfAction
        Start-Sleep -Milliseconds 250
        if((Get-Content "$profileDir/settings.json" -Raw|ConvertFrom-Json).boxes.'2'.locked -ne ($nameOfAction -eq '锁定')){throw "lock failed"}
        Record-Event "PASS $nameOfAction"
    }
    Invoke-Menu $h 240 22 '收起'
    Wait-Layout {param($s) $s.groups[1].folded} 'fold'
    Invoke-Menu $h 240 22 '展开'
    Wait-Layout {param($s) !$s.groups[1].folded} 'expand'
    Invoke-Menu $h 240 22 '脱离组合盒子'
    Wait-Layout {param($s) $s.groups.Count -eq 5 -and $s.groups[1].tabs.Count -eq 5} 'detach'
    Invoke-Menu $h 240 22 '撤销上次布局更改'
    Wait-Layout {param($s) $s.groups.Count -eq 4 -and $s.groups[1].tabs.Count -eq 6} 'undo detach'
    Invoke-Menu $h 240 22 '分离组合盒子'
    Wait-Layout {param($s) $s.groups.Count -eq 9 -and $s.groups[1].tabs.Count -eq 1} 'split'
    Invoke-Menu $h 240 22 '撤销上次布局更改'
    Wait-Layout {param($s) $s.groups.Count -eq 4 -and $s.groups[1].tabs.Count -eq 6} 'undo split'
}
