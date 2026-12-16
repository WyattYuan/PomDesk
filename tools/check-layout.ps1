#Requires -Version 7
# Validate existing synthetic screenshots, or capture a fresh set with -Capture.
# Coordinates use the GPUI client scale. Never send input to the foreground.
[CmdletBinding()]
param(
    [string]$OutDir = "$PSScriptRoot\..\evidence\v1.0.11\layout-check",
    [switch]$Capture,
    [string]$BinDir = "$PSScriptRoot\..\release\qa-v1",
    [string]$Origin = ''
)
Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName System.Drawing
$pages = 'general','appearance','interaction','manage','rules','backups','extensions','about'

function Invoke-HiddenLayout {
    param([string]$Theme)
    $exe = (Resolve-Path -LiteralPath "$BinDir\pomdesk-settings.exe").ProviderPath
    $info = [Diagnostics.ProcessStartInfo]::new($exe)
    $info.ArgumentList.Add('--lab')
    $dir = (New-Item -ItemType Directory -Force -Path "$OutDir\$Theme").FullName
    $info.WorkingDirectory = $dir
    $info.UseShellExecute = $false
    $info.WindowStyle = 'Hidden'
    $info.CreateNoWindow = $true
    $info.RedirectStandardOutput = $true
    $info.RedirectStandardError = $true
    foreach ($key in @($info.Environment.Keys -like 'POMDESK*')) {
        [void]$info.Environment.Remove($key)
    }
    $info.Environment['POMDESK_OFFSCREEN'] = '1'
    $info.Environment['POMDESK_LAYOUT_CHECK'] = $Theme
    if ($Origin) { $info.Environment['POMDESK_TEST_ORIGIN'] = $Origin }
    $started = [DateTime]::UtcNow
    $process = [Diagnostics.Process]::Start($info)
    try {
        $output = $process.StandardOutput.ReadToEndAsync()
        $errors = $process.StandardError.ReadToEndAsync()
        if (!$process.WaitForExit(120000)) {
            $process.Kill()
            throw "Hidden $Theme editor timed out"
        }
        $errors.Result | Set-Content -LiteralPath "$dir\errors.log" -NoNewline
        $output.Result | Set-Content -LiteralPath "$dir\stdout.log" -NoNewline
        $count = @(Get-ChildItem -LiteralPath $dir -Filter '*.png' -File | Where-Object LastWriteTimeUtc -ge $started).Count
        if ($process.ExitCode -or $count -ne 56 -or $output.Result -notmatch '(?m)^LAYOUT dpi=\d+') {
            throw "$Theme capture failed, check -EditorLab build and $dir\errors.log"
        }
        (Get-FileHash -LiteralPath $exe).Hash | Set-Content -LiteralPath "$dir\editor.sha256" -Encoding ascii
    } finally { $process.Dispose() }
}

function Get-BodyHash {
    param([Drawing.Bitmap]$Image, [int]$Gutter)
    $rect = [Drawing.Rectangle]::new(0, 0, $Image.Width - $Gutter, $Image.Height)
    $copy = $Image.Clone($rect, [Drawing.Imaging.PixelFormat]::Format32bppArgb)
    try {
        $data = $copy.LockBits($rect, [Drawing.Imaging.ImageLockMode]::ReadOnly, $copy.PixelFormat)
        try {
            if ($data.Stride -ne $rect.Width * 4) { throw 'Unexpected bitmap stride' }
            $bytes = [byte[]]::new($data.Stride * $rect.Height)
            [Runtime.InteropServices.Marshal]::Copy($data.Scan0, $bytes, 0, $bytes.Length)
            return [Convert]::ToHexString([Security.Cryptography.SHA256]::HashData($bytes))
        } finally { $copy.UnlockBits($data) }
    } finally { $copy.Dispose() }
}

function Test-LayoutGroup {
    param([string]$Dir, [string]$Size)
    $header = $null
    $scale = 1.
    foreach ($page in $pages) {
        $image = [Drawing.Bitmap]::new("$Dir\$Size-$page.png")
        try {
            if (!$header) {
                $width = $image.Width
                $height = $image.Height
                $scale = [math]::Round($width / $(if ($Size -eq 'regular') { 1080. } else { 800. }) * 4) / 4
                $log = Get-Content -LiteralPath "$Dir\stdout.log" -Raw -ErrorAction SilentlyContinue
                if ($log -and $log -match 'LAYOUT dpi=(\d+)') { $scale = [double]$Matches[1] / 96. }
            }
            if ($image.Width -ne $width -or $image.Height -ne $height) { throw "Page size mismatch on $page" }
            $bg = $image.GetPixel([int]($width - 20*$scale),[int](180*$scale)).ToArgb()
            $mid = [int](($width + 224*$scale) / 2)
            $y = [int](155*$scale)
            while ($y -lt 162*$scale -and $image.GetPixel($mid,$y).ToArgb() -eq $bg) { $y++ }
            $left = [int](236*$scale)
            $right = [int]($width - 15*$scale)
            while ($left -lt $mid -and $image.GetPixel($left,$y).ToArgb() -eq $bg) { $left++ }
            while ($right -gt $mid -and $image.GetPixel($right-1,$y).ToArgb() -eq $bg) { $right-- }
            if ([math]::Abs($y - 157*$scale) -gt 1 -or ($right - $left) -lt 490*$scale) {
                throw "Missing first divider in $Dir\$Size-$page.png"
            }
            $position = "$left,$y,$right"
            if ($header -and $header -ne $position) { throw "Misalignment $page at $position vs $header" }
            $header = $position
        } finally { $image.Dispose() }
    }
    $body = $null
    $thumbs = [ordered]@{}
    foreach ($state in 'scroll','hover','idle') {
        $image = [Drawing.Bitmap]::new("$Dir\$Size-manage-$state.png")
        try {
            $pixels = Get-BodyHash $image ([int](16*$scale))
            if ($body -and $body -ne $pixels) { throw "Content moved on scrollbar transition in $Dir\$Size" }
            $body = $pixels
            $row = [int](260*$scale)
            $thumb = @(
                for ($x=[int]($width - 18*$scale); $x -lt $width; $x++) {
                    if ($image.GetPixel($x, $row).ToArgb() -ne $bg) { $x }
                }
            )
            $expected = @{scroll=4; hover=8; idle=0}[$state]
            if ([math]::Abs($thumb.Count - $expected*$scale) -gt 1 -or
                ($state -eq 'idle' -and $thumb.Count) -or
                ($thumb.Count -and [math]::Abs($width - $thumb[-1] - 1 - 5*$scale) -gt 1)) {
                throw "$Size $state unexpected thumb pixels: $thumb"
            }
            $thumbs[$state] = $thumb.Count / $scale
        } finally { $image.Dispose() }
    }
    if (($width - $right) -lt 16*$scale) { throw "Scrollbar hitbox overlaps content on $Size" }
    [pscustomobject]@{
        folder = Split-Path $Dir -Leaf
        size = $Size
        dpi = [int]($scale*96)
        width = $width / $scale
        height = $height / $scale
        pages = $pages.Count
        first_divider = $y / $scale
        content_left = $left / $scale
        content_right = $right / $scale
        hitbox_gap = ($width - $right)/$scale - 16
        thumb = $thumbs
        body_unchanged = $true
    }
}

if ($Capture) {
    foreach ($theme in 'light','dark') { Invoke-HiddenLayout $theme }
}
$results = foreach ($dir in Get-ChildItem -LiteralPath $OutDir -Directory) {
    if (!(Test-Path -LiteralPath "$($dir.FullName)\regular-general.png")) { continue }
    foreach ($size in 'regular','narrow') { Test-LayoutGroup $dir.FullName $size }
}
if (!$results) { throw 'No screenshots. Use a snapshots editor and -Capture.' }
$results | ConvertTo-Json -Depth 5 | Set-Content -LiteralPath "$OutDir\metrics.json"
$results | Format-Table folder,size,dpi,width,height,pages,first_divider,hitbox_gap,body_unchanged
