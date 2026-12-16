#Requires -Version 7
# Use the QA package with the editor's snapshots feature. Never build or launch the installed copy.
param(
    [string[]]$Modes = @(),
    [string]$BinDir = "$PSScriptRoot\..\release\qa-v1",
    [Alias('Output')][string]$OutDir = "$PSScriptRoot\..\evidence\v1.0.11\editor-test"
)
Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'

function Invoke-EditorTrial {
    param([string]$Mode, [string]$Lab, [int]$Cycles, [string]$Evidence, [string]$Stage)
    $info = [Diagnostics.ProcessStartInfo]::new("$Stage\PomDesk.exe")
    $info.ArgumentList.Add('--lab')
    $info.ArgumentList.Add($Lab)
    if ($Mode -eq 'manage') { $info.ArgumentList.Add('--collect-desktop') }
    $info.WorkingDirectory = $Evidence
    $info.UseShellExecute = $false
    $info.WindowStyle = 'Hidden'
    $info.CreateNoWindow = $true
    $info.RedirectStandardOutput = $true
    $info.RedirectStandardError = $true
    $info.StandardOutputEncoding = [Text.Encoding]::UTF8
    $info.StandardErrorEncoding = [Text.Encoding]::UTF8
    foreach ($key in @($info.Environment.Keys -like 'POMDESK*')) {
        [void]$info.Environment.Remove($key)
    }
    $info.Environment['POMDESK_OFFSCREEN'] = '1'
    $info.Environment['POMDESK_TEST_EDITOR'] = if ($Mode -eq 'manage') { '0' } else { "$Cycles" }
    $info.Environment['POMDESK_TEST_ACTION'] = $Mode
    $info.Environment['TEMP'] = $info.Environment['TMP'] = "$Stage\tmp"
    $timer = [Diagnostics.Stopwatch]::StartNew()
    $p = [Diagnostics.Process]::Start($info)
    try {
        $stdout = $p.StandardOutput.ReadToEndAsync()
        $stderr = $p.StandardError.ReadToEndAsync()
        $timeout = !$p.WaitForExit(30000 + 10000 * $Cycles)
        $timer.Stop()
        [pscustomobject]@{host_pid=$p.Id; timeout=$timeout; elapsed_ms=$timer.ElapsedMilliseconds} |
            ConvertTo-Json | Set-Content -LiteralPath "$Evidence\timing.json"
        if ($timeout) {
            # This is the private host we just started, including its own hosted editor.
            $p.Kill($true)
            $p.WaitForExit()
        }
        if (!$stdout.Wait(5000) -or !$stderr.Wait(5000)) { throw "$Mode did not close its pipes" }
        $stdout.Result | Set-Content -LiteralPath "$Evidence\events.log" -NoNewline
        $stderr.Result | Set-Content -LiteralPath "$Evidence\errors.log" -NoNewline
        if ($timeout -or $p.ExitCode -ne 0 -or $stderr.Result -match 'panicked at|SAVE_FAILED|本次布局保存失败') {
            throw "$Mode failed (timeout=$timeout, host exit=$($p.ExitCode)). See $Evidence"
        }
        # After process exit Windows can briefly keep an image mapped.
        # Require exclusive access to both images before reusing the stage.
        foreach ($image in 'pomdesk-settings.exe','PomDesk.exe') {
            $wait = [Diagnostics.Stopwatch]::StartNew()
            while ($true) {
                try {
                    [IO.File]::Open("$Stage\$image", 'Open', 'Write', 'None').Dispose()
                    break
                } catch [IO.IOException], [UnauthorizedAccessException] {
                    if ($wait.ElapsedMilliseconds -ge 2000) { throw }
                    Start-Sleep -Milliseconds 50
                }
            }
        }
        return $stdout.Result
    } finally {
        $p.Dispose()
    }
}

function Test-EditorEvents {
    param([string]$Mode, [string]$Events, [int]$Cycles, [int]$Size)
    $lines = $Events -split '\r?\n'
    if (!($lines -match '^READY .* groups=4 .* tray=false ')) { throw "$Mode missing isolated host" }
    $commands = @($lines -match '^MANAGE ')
    if ($Mode -eq 'manage') {
        if ($commands.Count -ne 1 -or $commands[0] -ne 'MANAGE Organize' -or
            !($lines -eq 'PREVIEW candidates=2 unmatched=0')) {
            throw 'Expected a read-only preview of both lab files'
        }
    } elseif ($Mode -in 'days','invalid-days') {
        if ($commands.Count -ne 1 -or $commands[0] -ne 'MANAGE ListBackups') { throw 'Unexpected backup operation' }
    } elseif ($commands.Count) {
        throw "$Mode sent a management request with unsaved changes"
    }
    $expected = switch ($Mode) {
        'save'    { 2 }
        'undo'    { 2 }
        'fast-undo' { 1 }
        'drag'    { 1 }
        'days'    { 1 }
        'rules'   { 1 }
        'confirm' { 1 }
        'failure' { 1 }
        default   { 0 }
    }
    $writes = @($lines -match '^APPLY ')
    $success = if ($Mode -eq 'failure') { 'false' } else { 'true' }
    if ($writes.Count -ne $expected -or ($writes -notmatch " ok=$success$")) {
        throw "$Mode unexpected preference commits ($expected expected): $writes"
    }
    # Require each window to close and restore independently, including ten reopens.
    $code = if ($Mode -eq 'crash') { 3 } else { 0 }
    $pending = if ($Mode -in 'preview','crash') { 'true' } else { 'false' }
    $exited = $closed = $false
    $sessions = 0
    foreach ($line in $lines) {
        if ($line -match '^EDITOR .* closed=true$') {
            if ($closed -or $line -ne "EDITOR ready=true preview=$pending closed=true") {
                throw "$Mode unexpected preview state on close: $line"
            }
            $closed = $true
        }
        if ($line -match '^EDITOR exit=') {
            if (!$closed -or $exited -or $line -ne "EDITOR exit=Some($code)") {
                throw "$Mode expected editor exit $code, got $line"
            }
            $exited = $true
        }
        if ($line -match '^RESTORED ') {
            if (!$exited -or $line -ne "RESTORED icon_size=$Size") {
                throw "$Mode unexpected session result: $line"
            }
            $sessions++
            $exited = $closed = $false
        }
    }
    if ($sessions -ne $Cycles -or $closed -or $exited) {
        throw "$Mode completed $sessions of $Cycles sessions"
    }
}

$bin = (Resolve-Path -LiteralPath $BinDir).ProviderPath
$id = [guid]::NewGuid().ToString('N').Substring(0, 20)
$results = (New-Item -ItemType Directory -Path (Join-Path $OutDir $id)).FullName
$target = [IO.Path]::GetFullPath("$PSScriptRoot\..\target\check-settings")
$stage = (New-Item -ItemType Directory -Path "$target\$id").FullName
Write-Output "Evidence: $results"
try {
    [void](New-Item -ItemType Directory -Path "$stage\tmp")
    $hashes = foreach ($file in 'PomDesk.exe', 'pomdesk-settings.exe') {
        Copy-Item -LiteralPath "$bin\$file" -Destination $stage
        "$((Get-FileHash -LiteralPath "$stage\$file" -Algorithm SHA256).Hash)  $file"
    }
    $hashes | Set-Content -LiteralPath "$results\SHA256SUMS"
    $summary = foreach ($mode in 'preview', 'save', 'manage', 'rules', 'confirm', 'rename', 'undo', 'fast-undo', 'drag', 'days', 'invalid-days', 'invalid-rule', 'failure', 'crash', 'cycle') {
        if ($Modes.Count -and $mode -notin $Modes -and !($mode -eq 'save' -and 'manage' -in $Modes)) { continue }
        $cycles = if ($mode -eq 'cycle') { 10 } else { 1 }
        # Launch a second host against the saved profile to verify disk reload and management.
        $lab = if ($mode -eq 'manage') { "save-$id" } else { "$mode-$id" }
        $dir = "$stage\lab\$lab"
        $file = "$dir\settings.json"
        $evidence = (New-Item -ItemType Directory -Path "$results\$mode").FullName
        $size = if ($mode -in 'save', 'manage') { 64 } else { 55 }
        if ($mode -eq 'save') {
            [void](New-Item -ItemType Directory -Path "$dir\desktop", "$dir\storage")
            foreach ($name in '文档.txt', 'sample.md') {
                Set-Content -LiteralPath "$dir\desktop\$name" -Value $name -NoNewline
            }
            @{storage_root="$dir\storage"; backup_days=30} | ConvertTo-Json | Set-Content -LiteralPath $file
        }
        $lock = $null
        try {
            if ($mode -eq 'failure') {
                # Refuse atomic replacement of only this disposable settings file.
                [void](New-Item -ItemType Directory -Path $dir)
                '{"backup_days":30}' | Set-Content -LiteralPath $file
                $initial = (Get-FileHash -LiteralPath $file).Hash
                $lock = [IO.File]::Open($file, 'Open', 'Read', 'Read')
            }
            $events = Invoke-EditorTrial $mode $lab $cycles $evidence $stage
        } finally {
            if ($lock) { $lock.Dispose() }
        }
        Test-EditorEvents $mode $events $cycles $size
        $layout = Get-Content -LiteralPath "$dir\layout.json" -Raw | ConvertFrom-Json
        if ($layout.app -notmatch '^1\.0\.' -or $layout.settings_required -ne ($mode -in 'save','manage','rules','confirm','failure','fast-undo','drag','days') -or
            (Test-Path -LiteralPath "$dir\config.pending")) {
            throw "$mode invalid layout or partial settings transaction"
        }
        if ($mode -eq 'save') {
            $config = Get-Content -LiteralPath $file -Raw | ConvertFrom-Json
            $first = [string]$layout.layout.groups[0].id
            $custom = $config.boxes.$first
            if (@($config.boxes.psobject.Properties).Count -ne 1 -or $custom.icon_size -ne 64 -or
                $custom.blur -ne $false -or $custom.labels -ne $false -or $custom.border -ne $false -or
                $config.defaults.icon_size -ne 55 -or $config.defaults.label_size -ne 13 -or !$config.defaults.labels -or !$config.defaults.blur -or
                !$config.defaults.border -or $config.storage_root -ne "$dir\storage" -or
                $config.login_startup -or $config.hotkey -or $config.rules.startup -or $config.rules.realtime) {
                throw 'Save changed unrelated settings or lost the box override'
            }
            Copy-Item -LiteralPath $file -Destination $evidence
            $saved = (Get-FileHash -LiteralPath $file).Hash
        } elseif ($mode -eq 'manage') {
            if ((Get-FileHash -LiteralPath $file).Hash -ne $saved -or
                (Get-ChildItem -LiteralPath "$dir\storage" -Force)) { throw 'Organize committed changes' }
            foreach ($name in '文档.txt', 'sample.md') {
                if ((Get-Content -LiteralPath "$dir\desktop\$name" -Raw) -cne $name) {
                    throw "Preview modified $name"
                }
            }
            if ((Get-Item -LiteralPath "$evidence\preview.png").Length -lt 1024) { throw 'Missing preview' }
        } elseif ($mode -in 'rules', 'confirm') {
            $config = Get-Content -LiteralPath $file -Raw | ConvertFrom-Json
            if (!$config.show_hidden -or (($config.rules.entries[0].name -ceq '试验规则') -ne ($mode -eq 'confirm'))) {
                throw "$mode mixed the preference and the local rule edit"
            }
        } elseif ($mode -eq 'drag') {
            $config = Get-Content -LiteralPath $file -Raw | ConvertFrom-Json
            if ($config.defaults.opacity -eq 13 -or (Get-Item "$evidence\during.png").Length -lt 1024) {
                throw 'Slider did not commit the preview on release'
            }
            if ($events -notmatch '(?m)^EDITOR ready=true preview=true closed=false' -or
                $events.IndexOf('preview=true') -gt $events.IndexOf('APPLY revision=')) {
                throw 'Slider did not show an intermediate preview before commit'
            }
            Copy-Item -LiteralPath $file -Destination $evidence
        } elseif ($mode -eq 'days') {
            $config = Get-Content -LiteralPath $file -Raw | ConvertFrom-Json
            if ($config.backup_days -ne 21) { throw 'Valid retention days not saved on close' }
        } elseif ($mode -eq 'fast-undo') {
            $config = Get-Content -LiteralPath $file -Raw | ConvertFrom-Json
            if (!$config.snap -or !$config.show_hidden) { throw 'Undo lost an earlier edit' }
        } elseif ($mode -eq 'undo') {
            $config = Get-Content -LiteralPath $file -Raw | ConvertFrom-Json
            if (!$config.snap) { throw 'Undo was not persisted' }
        } elseif ($mode -eq 'failure') {
            if ((Get-FileHash -LiteralPath $file).Hash -ne $initial -or
                (Get-Item -LiteralPath "$evidence\failure.png").Length -lt 1024) {
                throw 'Write rejection did not preserve the old settings and show an error'
            }
        } elseif (Test-Path -LiteralPath $file) {
            throw "Unexpected settings write on $mode"
        }
        Write-Host "$mode passed ($cycles sessions, restored size $size)"
        [pscustomobject]@{ mode=$mode; sessions=$cycles; restored_icon_size=$size; passed=$true }
    }
    if (!$summary) { throw "No matching trial" }
    $summary | ConvertTo-Json | Set-Content -LiteralPath "$results\summary.json"
    # Stable paths for the local visual review. Keep raw evidence per run.
    foreach ($mode in 'drag','manage','failure') {
        if (Test-Path -LiteralPath "$results\$mode") {
            $folder = (New-Item -ItemType Directory -Force -Path "$OutDir\gallery\$mode").FullName
            Get-ChildItem -LiteralPath "$results\$mode" -Filter '*.png' -File | Copy-Item -Destination $folder
        }
    }
} finally {
    if ((Resolve-Path -LiteralPath $stage).ProviderPath -eq "$target\$id") {
        Remove-Item -LiteralPath $stage -Recurse -Force
    }
}
