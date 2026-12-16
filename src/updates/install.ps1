$ErrorActionPreference = 'Stop'
[Console]::OutputEncoding = [Text.UTF8Encoding]::new($false)
$common = @('pomdesk-settings.exe', 'NOTICE.txt', 'PomDesk.exe')
$cli = 'pomdesk-cli.exe'
$documents = @('LICENSE', '试用说明.txt')
$configs = @('layout.json', 'layout.bak', 'settings.json', 'config.pending')

function Assert-LocalPath([string]$Path) {
    if ($Path -notmatch '^[A-Za-z]:\\[^:]*$' -or
        [IO.DriveInfo]::new($Path.Substring(0, 1)).DriveType -notin 'Fixed', 'Removable') {
        throw '请选择本机磁盘上的文件。'
    }
    $full = [IO.Path]::GetFullPath($Path)
    $current = $full.Substring(0, 3)
    foreach ($part in $full.Substring(3).Split('\')) {
        $current = [IO.Path]::Combine($current, $part)
        if ([IO.File]::GetAttributes($current) -band [IO.FileAttributes]::ReparsePoint) {
            throw '更新路径不能经过链接或重解析点。'
        }
    }
}

function Get-Digest([IO.Stream]$Stream) {
    $Stream.Position = 0
    $sha = [Security.Cryptography.SHA256]::Create()
    try { return [BitConverter]::ToString($sha.ComputeHash($Stream)).Replace('-', '') }
    finally { $sha.Dispose() }
}

function Assert-Executable([IO.Stream]$Stream) {
    $reader = [IO.BinaryReader]::new($Stream, [Text.Encoding]::ASCII, $true)
    try {
        $Stream.Position = 0
        if ($reader.ReadUInt16() -ne 0x5A4D) { throw '无效的程序文件。' }
        $Stream.Position = 60
        $Stream.Position = $reader.ReadUInt32()
        if ($reader.ReadUInt32() -ne 0x4550 -or $reader.ReadUInt16() -ne 0x8664) {
            throw '更新包不包含 Windows x64 程序。'
        }
    } finally { $reader.Dispose() }
}

function Assert-Cli([string]$Path, [string]$Version) {
    $info = [Diagnostics.FileVersionInfo]::GetVersionInfo($Path)
    if ($info.ProductName -cne 'PomDesk' -or $info.OriginalFilename -cne $cli -or
        $info.ProductVersion -cne $Version) {
        throw "$Path 不是与主程序版本匹配的 PomDesk 命令行工具。"
    }
}

function Read-Package([string]$Path, [string]$Stage) {
    Assert-LocalPath $Path
    $name = [IO.Path]::GetFileName($Path)
    if ($name -cnotmatch '^PomDesk-v([0-9]+\.[0-9]+\.[0-9]+)-win-x64\.zip$') {
        throw '请选择 PomDesk-v版本号-win-x64.zip。'
    }
    $version = $Matches[1]
    if ([version]$version -le [version]$env:POMDESK_CURRENT) { throw '更新包的版本必须高于当前版本。' }
    if ([IO.File]::Exists($Path + ':Zone.Identifier') -and
        [IO.File]::ReadAllText($Path + ':Zone.Identifier') -match '(?im)^\s*ZoneId\s*=\s*[34]\s*$') {
        throw '此包带有互联网来源标记。个人试用版仅支持可信的本地构建。'
    }
    $list = [IO.Path]::Combine([IO.Path]::GetDirectoryName($Path), 'SHA256SUMS.txt')
    if (![IO.File]::Exists($list)) { throw '请把 SHA256SUMS.txt 放到更新包所在目录。' }
    Assert-LocalPath $list
    if ([IO.FileInfo]::new($list).Length -gt 16KB) { throw '校验文件过大。' }
    $expected = @{}
    foreach ($line in [IO.File]::ReadAllLines($list)) {
        if ($line -notmatch '^([0-9a-f]{64})  (.+)$' -or $expected.ContainsKey($Matches[2])) {
            throw 'SHA256SUMS.txt 格式错误或记录重复。'
        }
        $expected[$Matches[2]] = $Matches[1]
    }
    $stream = [IO.File]::OpenRead($Path)
    try {
        if ($stream.Length -gt 64MB) { throw '更新包过大。' }
        $hash = Get-Digest $stream
        if ($expected[$name] -ne $hash) { throw '更新包的 SHA-256 与清单不符。' }
        if ($Stage -and $env:POMDESK_PIN -ne $hash) { throw '确认后更新包发生变化。' }
        $stream.Position = 0
        $archive = [IO.Compression.ZipArchive]::new($stream)
        $files = switch ($archive.Entries.Count) {
            5 { 'LICENSE', $cli }
            4 { if ($archive.GetEntry('LICENSE')) { 'LICENSE' } else { '试用说明.txt' } }
            default { throw '更新包文件数量错误。' }
        }
        $files = @($files) + $common
        foreach ($file in $files) {
            $entry = $archive.GetEntry($file)
            if (!$entry -or $entry.FullName -cne $file -or $entry.Length -le 0 -or $entry.Length -gt 64MB -or
                ($entry.ExternalAttributes -band 0x400) -or (($entry.ExternalAttributes -shr 16) -band 0xf000) -eq 0xa000) {
                throw "缺少或无效的文件 $file。"
            }
            if ($Stage) {
                $out = [IO.File]::Open([IO.Path]::Combine($Stage, $file), 'CreateNew')
            } else {
                $out = [IO.MemoryStream]::new([int]$entry.Length)
            }
            try {
                $source = $entry.Open()
                $buffer = [byte[]]::new(65536)
                while (($n = $source.Read($buffer, 0, $buffer.Length)) -gt 0) {
                    if ($out.Length + $n -gt $entry.Length) { throw '解压数据超出声明大小。' }
                    $out.Write($buffer, 0, $n)
                }
                if ($out.Length -ne $entry.Length) { throw '更新包内容不完整。' }
                if ($file.EndsWith('.exe')) {
                    if ($expected[$file] -ne (Get-Digest $out)) { throw "$file 的 SHA-256 与清单不符。" }
                    Assert-Executable $out
                }
            } finally {
                $out.Dispose()
                if ($source) { $source.Dispose() }
            }
        }
    } finally {
        if ($archive) { $archive.Dispose() }
        $stream.Dispose()
    }
    if ($Stage) {
        $info = [Diagnostics.FileVersionInfo]::GetVersionInfo([IO.Path]::Combine($Stage, 'PomDesk.exe'))
        if ($info.ProductName -cne 'PomDesk' -or $info.ProductVersion -cne $version) {
            throw '主程序版本与更新包不符。'
        }
        if ($cli -in $files) { Assert-Cli "$Stage\$cli" $version }
    }
    $result = @{ version = $version; sha256 = $hash }
    if ($Stage) { $result.files = $files }
    return $result
}

function Start-Program([string]$Exe, [string]$Signal) {
    $start = [Diagnostics.ProcessStartInfo]::new($Exe)
    $start.UseShellExecute = $false
    $start.WorkingDirectory = [IO.Path]::GetDirectoryName($Exe)
    foreach ($key in 'POMDESK_INSTALL_PID','POMDESK_CONFIG','POMDESK_PIN','POMDESK_ZIP','POMDESK_CURRENT','POMDESK_UPDATE_READY') {
        [void]$start.Environment.Remove($key)
    }
    if ($Signal) { $start.Environment['POMDESK_UPDATE_READY'] = $Signal }
    return [Diagnostics.Process]::Start($start)
}

function Install-Package {
    $parent = [Diagnostics.Process]::GetProcessById([int]$env:POMDESK_INSTALL_PID)
    $exe = $parent.MainModule.FileName
    if ([IO.Path]::GetFileName($exe) -ne 'PomDesk.exe') { throw '仅支持更新 PomDesk.exe。' }
    $app = [IO.Path]::GetDirectoryName($exe)
    $config = $env:POMDESK_CONFIG
    Assert-LocalPath $app
    Assert-LocalPath $config
    $id = [guid]::NewGuid().ToString('N')
    $eventName = 'Local\PomDesk.Update.' + $id
    $ready = [Threading.EventWaitHandle]::new($false, 'ManualReset', $eventName)
    $stage = [IO.Directory]::CreateDirectory("$app\.pomdesk-new-$id").FullName
    try {
        $package = Read-Package $env:POMDESK_ZIP $stage
        $hasCli = [IO.File]::Exists("$app\$cli")
        if ($hasCli) {
            if ($cli -notin $package.files) { throw '此安装已包含命令行工具，请选择含 pomdesk-cli.exe 的完整更新包。' }
            Assert-LocalPath "$app\$cli"
            Assert-Cli "$app\$cli" $env:POMDESK_CURRENT
        } elseif ($cli -in $package.files -and [IO.Directory]::Exists("$app\$cli")) {
            throw "$cli 已被同名目录占用。"
        }
        $updates = [IO.Directory]::CreateDirectory("$config\updates").FullName
        Assert-LocalPath $updates
        $backup = [IO.Directory]::CreateDirectory("$updates\$id").FullName
        $status = "$backup\status.txt"
        # A previous upgrade may have left both documents. Leave unrelated files in place.
        $installedDocs = @($documents | Where-Object { [IO.File]::Exists("$app\$_") })
        if (!$installedDocs.Count) { throw '当前安装缺少许可文件或试用说明。' }
        $installed = $installedDocs + $common
        if ($hasCli) { $installed += $cli }
        foreach ($file in $installed) {
            Assert-LocalPath "$app\$file"
            [IO.File]::Copy("$app\$file", "$backup\$file")
        }
        [IO.File]::WriteAllText($status, "等待退出 $env:POMDESK_CURRENT -> $($package.version)")
        [Console]::WriteLine('READY')
        if (!$parent.WaitForExit(30000)) {
            [IO.File]::WriteAllText($status, '原进程未退出，未安装。')
            return
        }

        $changed = @()
        try {
            foreach ($file in $configs) {
                if ([IO.File]::Exists("$config\$file")) {
                    Assert-LocalPath "$config\$file"
                    [IO.File]::Copy("$config\$file", "$backup\$file")
                }
            }
            [IO.File]::WriteAllText($status, '正在替换程序文件。')
            foreach ($file in $package.files) {
                [IO.File]::Move("$stage\$file", "$app\$file", ($file -in $installed))
                $changed += $file
            }
            $candidate = Start-Program $exe $eventName
            $timer = [Diagnostics.Stopwatch]::StartNew()
            while (!$ready.WaitOne(100)) {
                if ($candidate.HasExited -or $timer.Elapsed.TotalSeconds -ge 30) {
                    throw '新版启动失败或超时。'
                }
            }
            if ($candidate.HasExited) { throw '新版意外退出。' }
        } catch {
            $failure = $_.Exception.Message
            if ($candidate -and !$candidate.HasExited) {
                $candidate.Kill()
                $candidate.WaitForExit()
            }
            foreach ($file in $changed) {
                if ($file -notin $installed) {
                    [IO.File]::Move("$app\$file", "$stage\$file")
                    continue
                }
                [IO.File]::Copy("$backup\$file", "$stage\$file")
                [IO.File]::Move("$stage\$file", "$app\$file", $true)
            }
            if ($candidate) {
                foreach ($file in $configs) {
                    if ([IO.File]::Exists("$backup\$file")) {
                        [IO.File]::Copy("$backup\$file", "$backup\$file.restore")
                        [IO.File]::Move("$backup\$file.restore", "$config\$file", $true)
                    } elseif ([IO.File]::Exists("$config\$file")) {
                        [IO.File]::Move("$config\$file", "$backup\$file.failed")
                    }
                }
            }
            [void](Start-Program $exe)
            [IO.File]::WriteAllText($status, "已回滚 $failure")
            return
        }
        [IO.File]::WriteAllText($status, "已更新到 $($package.version)")
    } catch {
        if ($status) { [IO.File]::WriteAllText($status, "更新中断。$($_.Exception.Message)") }
        throw
    } finally {
        $ready.Dispose()
        foreach ($file in ($common + $documents + $cli)) { [IO.File]::Delete("$stage\$file") }
        [IO.Directory]::Delete($stage)
    }
}

try {
    if ($env:POMDESK_INSTALL_PID) {
        $lock = [Threading.Mutex]::new($false, 'Local\PomDesk.PackageInstall')
        if (!$lock.WaitOne(0)) { throw '已有更新正在进行。' }
        try { Install-Package } finally { $lock.ReleaseMutex() }
    } else {
        [Console]::WriteLine(((Read-Package $env:POMDESK_ZIP) | ConvertTo-Json -Compress))
    }
} catch {
    [Console]::WriteLine("更新失败。$($_.Exception.Message)")
    exit 1
}
