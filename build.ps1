#Requires -Version 7.0
[CmdletBinding()]
param(
    [switch]$Check,
    [switch]$Offline,
    [switch]$WithDriver,
    [switch]$Package,
    [switch]$LegacyBridge,
    [switch]$EditorLab,
    [string]$OutputDirectory
)
$ErrorActionPreference = 'Stop'
$PSNativeCommandUseErrorActionPreference = $true
if ($EditorLab -and $Package) { throw 'The snapshots editor is for testing only.' }
if ($LegacyBridge -and !$Package) { throw '-LegacyBridge requires -Package.' }
if (!$OutputDirectory) {
    $OutputDirectory = Join-Path $PSScriptRoot ($EditorLab ? 'release/qa-v1' : 'release/v1.0.10')
}

function Invoke-ProjectCargo {
    & cargo @args
    if ($LASTEXITCODE) { throw "cargo $($args[0]) failed ($LASTEXITCODE)" }
}

function New-PomDeskPackage([string]$Directory, [string]$Version, [string[]]$Paths) {
    $zip = Join-Path $Directory "PomDesk-v$Version-win-x64.zip"
    $staged = Join-Path $Directory ([IO.Path]::GetRandomFileName())
    try {
        $archive = [IO.Compression.ZipFile]::Open($staged, 'Create')
        try {
            foreach ($path in $Paths) {
                $entry = $archive.CreateEntry([IO.Path]::GetFileName($path), 'Optimal')
                $entry.LastWriteTime = [DateTimeOffset]'2026-12-14T00:00:00Z'
                $source = [IO.File]::OpenRead($path)
                try {
                    $destination = $entry.Open()
                    try { $source.CopyTo($destination) } finally { $destination.Dispose() }
                } finally { $source.Dispose() }
            }
        } finally { $archive.Dispose() }
        if ([IO.FileInfo]::new($staged).Length -gt 64MB) { throw 'Package exceeds updater size limit.' }
        $archive = [IO.Compression.ZipFile]::OpenRead($staged)
        try {
            if ($archive.Entries.Count -ne $Paths.Count) { throw 'Unexpected package contents' }
            foreach ($path in $Paths) {
                $name = [IO.Path]::GetFileName($path)
                $entry = $archive.GetEntry($name)
                if (!$entry -or $entry.FullName -cne $name -or $entry.Length -le 0 -or
                    $entry.Length -gt 64MB -or $entry.Length -ne [IO.FileInfo]::new($path).Length) {
                    throw "Invalid package entry: $name"
                }
                $inputStream = $entry.Open()
                try {
                    if ((Get-FileHash -InputStream $inputStream).Hash -ne (Get-FileHash -LiteralPath $path).Hash) {
                        throw "Package verification failed for $path"
                    }
                } finally { $inputStream.Dispose() }
            }
        } finally { $archive.Dispose() }
        [IO.File]::Move($staged, $zip, $true)
    } finally {
        if ([IO.File]::Exists($staged)) { [IO.File]::Delete($staged) }
    }
    $files = @($Paths | Where-Object { $_.EndsWith('.exe') }) + $zip
    $files | ForEach-Object {
        '{0}  {1}' -f (Get-FileHash -LiteralPath $_).Hash, [IO.Path]::GetFileName($_)
    } | Set-Content -Encoding ascii -LiteralPath (Join-Path $Directory 'SHA256SUMS.txt')
    Get-FileHash -LiteralPath $files
}

$original = @{}
foreach ($key in 'Path', 'CARGO_HOME', 'RUSTUP_HOME', 'CARGO_TARGET_DIR', 'CARGO_ENCODED_RUSTFLAGS') {
    $original[$key] = [Environment]::GetEnvironmentVariable($key)
}
Push-Location $PSScriptRoot
try {
    foreach ($key in 'CARGO_HOME', 'RUSTUP_HOME') {
        $homeDir = [Environment]::GetEnvironmentVariable($key, 'User')
        if ($homeDir) { [Environment]::SetEnvironmentVariable($key, $homeDir) }
    }
    if ($env:CARGO_HOME) { $env:Path = "$env:CARGO_HOME\bin;$env:Path" }
    $env:CARGO_TARGET_DIR = Join-Path $PSScriptRoot 'target/v0.2'
    $toolchain = rustup show active-toolchain
    if ($LASTEXITCODE -or $toolchain -notmatch 'x86_64-pc-windows-msvc') {
        throw 'PomDesk requires the x86_64-pc-windows-msvc Rust toolchain.'
    }
    Write-Host $toolchain
    $flags = @('--locked')
    if ($Offline) { $flags += '--offline' }
    if ($Check) {
        Invoke-ProjectCargo fmt --all '--' --check
        Invoke-ProjectCargo test @flags --all-targets
        Invoke-ProjectCargo clippy @flags --all-targets '--' -D warnings
    }
    $sysroot = rustc --print sysroot
    $rustCommit = (rustc -vV | Where-Object { $_ -match '^commit-hash: ' }) -replace '^commit-hash: ', ''
    $rustFlags = @()
    if ($env:CARGO_ENCODED_RUSTFLAGS) {
        $rustFlags += $env:CARGO_ENCODED_RUSTFLAGS.Split([char]31)
    } elseif ($env:RUSTFLAGS) {
        $rustFlags += $env:RUSTFLAGS.Trim() -split '\s+'
    }
    $rustFlags += "--remap-path-prefix=$sysroot\lib\rustlib\src\rust=/rustc/$rustCommit"
    if ($env:CARGO_HOME) { $rustFlags += "--remap-path-prefix=$env:CARGO_HOME\registry=/cargo" }
    $env:CARGO_ENCODED_RUSTFLAGS = $rustFlags -join [char]31
    $updaterManifest = 'updater/Cargo.toml'
    if ($Check) {
        Invoke-ProjectCargo fmt --manifest-path $updaterManifest '--' --check
        Invoke-ProjectCargo test --manifest-path $updaterManifest --release @flags
        Invoke-ProjectCargo clippy --manifest-path $updaterManifest --release --all-targets @flags '--' -D warnings
    }
    Invoke-ProjectCargo build --manifest-path $updaterManifest --release @flags
    $editorManifest = 'settings-app/Cargo.toml'
    if ($Check) {
        Invoke-ProjectCargo fmt --manifest-path $editorManifest '--' --check
        Invoke-ProjectCargo test --manifest-path $editorManifest --release @flags
        Invoke-ProjectCargo clippy --manifest-path $editorManifest --release --all-targets @flags '--' -D warnings
    }
    $editorFlags = if ($EditorLab) { @('--features', 'snapshots') } else { @() }
    Invoke-ProjectCargo build --manifest-path $editorManifest --release @flags @editorFlags
    $targets = @('--bin', 'PomDesk', '--bin', 'pomdesk-cli')
    if ($WithDriver) { $targets += @('--example', 'send_drop') }
    Invoke-ProjectCargo build --release @flags @targets
    $output = (New-Item -ItemType Directory -Force -Path $OutputDirectory).FullName
    $exe = Join-Path $output 'PomDesk.exe'
    $editor = Join-Path $output 'pomdesk-settings.exe'
    $cli = Join-Path $output 'pomdesk-cli.exe'
    $updater = Join-Path $output 'pomdesk-updater.exe'
    # Never replace just the editor when the live desktop host is locked.
    # Identical executables may be verified and packaged in place.
    $pending = foreach ($destination in $exe, $editor, $cli, $updater) {
        $binary = Join-Path $env:CARGO_TARGET_DIR ('release/' + [IO.Path]::GetFileName($destination))
        if (Test-Path -LiteralPath $destination) {
            if ((Get-FileHash -LiteralPath $binary).Hash -eq (Get-FileHash -LiteralPath $destination).Hash) { continue }
            try { [IO.File]::Open($destination, 'Open', 'Write', 'None').Dispose() }
            catch { throw "无法更新 $destination。请退出正在运行的版本，或用 -OutputDirectory 指定新目录。" }
        }
        [pscustomobject]@{ Source=$binary; Destination=$destination }
    }
    foreach ($file in $pending) {
        Copy-Item -LiteralPath $file.Source -Destination $file.Destination -Force
    }
    $version = (Get-Item -LiteralPath $exe).VersionInfo.ProductVersion
    if ($version -notmatch '^\d+\.\d+\.\d+$') { throw 'Unexpected executable version' }
    foreach ($helper in $editor, $cli, $updater) {
        $info = [Diagnostics.FileVersionInfo]::GetVersionInfo($helper)
        if ($info.ProductName -cne 'PomDesk' -or $info.OriginalFilename -cne [IO.Path]::GetFileName($helper) -or
            $info.ProductVersion -cne $version) { throw "Unexpected helper identity or version for $helper" }
    }
    $notice = Join-Path $output 'NOTICE.txt'
    $license = Join-Path $output 'LICENSE'
    $projectNotice = [IO.File]::ReadAllText((Join-Path $PSScriptRoot 'NOTICE'))
    $thirdParty = [IO.File]::ReadAllText((Join-Path $PSScriptRoot 'settings-app/NOTICE.txt'))
    $dependencies = [IO.File]::ReadAllText((Join-Path $PSScriptRoot 'THIRD-PARTY-NOTICES.txt'))
    if (!$projectNotice.Trim() -or !$thirdParty.Trim() -or !$dependencies.Trim()) { throw 'Empty attribution file.' }
    $combined = $projectNotice.TrimEnd(), $thirdParty.TrimEnd(), $dependencies -join "`r`n`r`n"
    [IO.File]::WriteAllText($notice, $combined)
    Copy-Item -LiteralPath (Join-Path $PSScriptRoot 'LICENSE') -Destination $license -Force
    if ($Package) {
        New-PomDeskPackage $output $version @($exe, $editor, $cli, $updater, $notice, $license)
        if ($LegacyBridge) {
            # Earlier updaters require this exact four-entry layout and ZIP name.
            $bridge = (New-Item -ItemType Directory -Force -Path (Join-Path $output 'legacy-bridge')).FullName
            $notes = Join-Path $bridge '试用说明.txt'
            $bridgeNotice = Join-Path $bridge 'NOTICE.txt'
            [IO.File]::WriteAllText($notes, "PomDesk $version 旧版升级包。此包不含命令行工具和更新器，请从同版本完整版获取 pomdesk-cli.exe 和 pomdesk-updater.exe。许可和第三方声明见 NOTICE.txt。`r`n")
            [IO.File]::WriteAllText($bridgeNotice, $combined.TrimEnd() + "`r`n`r`n" + [IO.File]::ReadAllText($license))
            New-PomDeskPackage $bridge $version @($exe, $editor, $notes, $bridgeNotice)
        }
    } else {
        Get-FileHash -LiteralPath $exe, $editor, $cli, $updater
    }
} finally {
    foreach ($key in $original.Keys) {
        if ($null -eq $original[$key]) { Remove-Item -LiteralPath "Env:$key" -ErrorAction SilentlyContinue }
        else { [Environment]::SetEnvironmentVariable($key, $original[$key]) }
    }
    Pop-Location
}
