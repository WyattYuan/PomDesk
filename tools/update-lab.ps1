#Requires -Version 7.3
$ErrorActionPreference = 'Stop'
$PSNativeCommandUseErrorActionPreference = $true
$repo = [IO.Path]::GetFullPath("$PSScriptRoot\..")
$lab = "$repo\target\update-lab"
$run = [IO.Directory]::CreateDirectory("$lab\$([guid]::NewGuid().ToString('N'))").FullName
$common = @('PomDesk.exe', 'pomdesk-settings.exe', 'NOTICE.txt')
$cli = 'pomdesk-cli.exe'
$licensed = $common + 'LICENSE'
$files = $licensed + $cli
$legacy = $common + '试用说明.txt'
$zipName = 'PomDesk-v2.0.0-win-x64.zip'
$build = "$lab\fixture"
$release = "$run\本地包 [x]"
$old = "$run\old"
$next = "$run\next"
foreach ($dir in $build,$old,$next,$release) { [void][IO.Directory]::CreateDirectory($dir) }

# A console fixture exercises the same embedded PowerShell and native event as the application.
@'
[package]
name = "update-lab"
version = "1.0.0"
edition = "2021"
publish = false

[[bin]]
name = "fixture"
path = "main.rs"

[dependencies]
serde = { version = "1", features = ["derive"] }
serde_json = "1"
windows = { version = "=0.62.2", features = ["Win32_Foundation", "Win32_System_Threading"] }
'@ | Set-Content -LiteralPath "$build\Cargo.toml"
@'
#[path = "../../../src/updates.rs"]
mod updates;
use std::{env, fs, path::Path, time::Duration};

fn main() -> Result<(), String> {
    let exe = env::current_exe().unwrap();
    let app = exe.parent().unwrap();
    let config = app.join("config");
    let args: Vec<_> = env::args().collect();
    match args.get(1).map(String::as_str) {
        Some("offline") => {
            env::remove_var("POMDESK_UPDATE_MANIFEST");
            assert!(updates::check()?.contains("未配置更新源"));
            env::set_var("POMDESK_UPDATE_MANIFEST", "invalid");
            assert!(updates::check().is_err());
        }
        Some("reject") => {
            let Err(error) = updates::inspect(Path::new(&args[2])) else { panic!("accepted") };
            assert!(error.contains(&args[3]), "{error}");
        }
        Some("reject-install") => {
            let package = updates::inspect(Path::new(&args[2]))?;
            let error = package.install(&config).unwrap_err();
            assert!(error.contains(&args[3]), "{error}");
        }
        Some("install") => {
            let zip = Path::new(&args[2]);
            let package = updates::inspect(zip)?;
            assert_eq!(package.version, "2.0.0");
            if args.len() == 4 {
                for name in [zip.file_name().unwrap().to_str().unwrap(), "SHA256SUMS.txt"] {
                    fs::copy(Path::new(&args[3]).join(name), zip.with_file_name(name)).unwrap();
                }
                let error = package.install(&config).unwrap_err();
                assert!(error.contains("发生变化"), "{error}");
            } else {
                package.install(&config)?;
            }
        }
        _ if env::var_os("POMDESK_UPDATE_READY").is_some() => {
            fs::write(config.join("layout.json"), "new").unwrap();
            fs::write(config.join("settings.json"), "new").unwrap();
            fs::write(config.join("layout.bak"), "new").unwrap();
            if app.join("hang").is_file() {
                fs::write(config.join("config.pending"), "pending").unwrap();
                std::thread::sleep(Duration::from_secs(120));
            }
            if app.join("crash").is_file() {
                std::process::exit(10);
            }
            updates::acknowledge();
            std::thread::sleep(Duration::from_millis(500));
        }
        _ => fs::write(app.join("restarted"), "old").unwrap(),
    }
    Ok(())
}
'@ | Set-Content -LiteralPath "$build\main.rs"
@'
1 VERSIONINFO
 FILEVERSION 2,0,0,0
 PRODUCTVERSION 2,0,0,0
 FILEOS 0x40004
 FILETYPE 1
BEGIN
 BLOCK "StringFileInfo"
 BEGIN
  BLOCK "040904b0"
  BEGIN
   VALUE "FileVersion", "2.0.0\0"
   VALUE "ProductName", "PomDesk\0"
   VALUE "ProductVersion", "2.0.0\0"
  END
 END
 BLOCK "VarFileInfo"
 BEGIN
  VALUE "Translation", 0x409, 1200
 END
END
'@ | Set-Content -LiteralPath "$build\version.rc" -Encoding ascii

$target = "$lab\target"
$flags = @('--offline', '--jobs', '2', '--target-dir', $target, '--manifest-path', "$build\Cargo.toml")
cargo test @flags
cargo clippy @flags --all-targets -- -D warnings
cargo build @flags
[IO.File]::Copy("$target\debug\fixture.exe", "$old\PomDesk.exe")
llvm-rc.exe /fo "$build\version.res" "$build\version.rc"
cargo rustc @flags -- -C "link-arg=$build\version.res"
[IO.File]::Copy("$target\debug\fixture.exe", "$next\PomDesk.exe")
if ([Diagnostics.FileVersionInfo]::GetVersionInfo("$next\PomDesk.exe").ProductVersion -ne '2.0.0') {
    throw 'Missing PE version in fixture'
}
foreach ($dir in $old,$next) {
    $version = if ($dir -eq $old) { '1.0.0' } else { '2.0.0' }
    $rc = [IO.File]::ReadAllText("$build\version.rc").Replace('2.0.0', $version).Replace(
        'VALUE "ProductName"', "VALUE `"OriginalFilename`", `"$cli\0`"`n   VALUE `"ProductName`"")
    [IO.File]::WriteAllText("$build\cli.rc", $rc)
    llvm-rc.exe /fo "$dir\cli.res" "$build\cli.rc"
    cargo rustc @flags -- -C "link-arg=$dir\cli.res"
    [IO.File]::Copy("$target\debug\fixture.exe", "$dir\$cli")
    [IO.File]::Copy("$dir\PomDesk.exe", "$dir\pomdesk-settings.exe")
    foreach ($file in 'LICENSE','试用说明.txt','NOTICE.txt') { [IO.File]::WriteAllText("$dir\$file", $dir) }
}

function New-TestPackage([string]$Dir, [string]$Notice = 'NOTICE.txt', [string[]]$Members = $files) {
    [void][IO.Directory]::CreateDirectory($Dir)
    $zip = "$Dir\$zipName"
    $archive = [IO.Compression.ZipFile]::Open($zip, 'Create')
    try {
        foreach ($file in $Members) {
            $entry = if ($file -eq 'NOTICE.txt') { $Notice } else { $file }
            [void][IO.Compression.ZipFileExtensions]::CreateEntryFromFile($archive, "$next\$file", $entry)
        }
    } finally { $archive.Dispose() }
    $binaries = @($Members | Where-Object { $_.EndsWith('.exe') } | ForEach-Object { "$next\$_" })
    ($binaries + $zip) | ForEach-Object {
        '{0}  {1}' -f (Get-FileHash -LiteralPath $_).Hash, [IO.Path]::GetFileName($_)
    } | Set-Content -LiteralPath "$Dir\SHA256SUMS.txt" -Encoding ascii
}

function Assert-SameFiles([string]$From, [string]$To, [string[]]$Members) {
    foreach ($file in $Members) {
        if ((Get-FileHash -LiteralPath "$From\$file").Hash -ne (Get-FileHash -LiteralPath "$To\$file").Hash) {
            throw "Unexpected content in $To\$file"
        }
    }
}

New-TestPackage $release
New-TestPackage "$run\bridge" -Members $legacy
New-TestPackage "$run\licensed" -Members $licensed
& "$old\PomDesk.exe" offline
New-TestPackage "$run\missing" -Members $common
& "$old\PomDesk.exe" reject "$run\missing\$zipName" '文件数量错误'
New-TestPackage "$run\extra" -Members ($files + '试用说明.txt')
& "$old\PomDesk.exe" reject "$run\extra\$zipName" '文件数量错误'
New-TestPackage "$run\duplicate" 'LICENSE'
& "$old\PomDesk.exe" reject "$run\duplicate\$zipName" '无效的文件'
New-TestPackage "$run\invalid" '../NOTICE.txt'
& "$old\PomDesk.exe" reject "$run\invalid\$zipName" '无效的文件'
[IO.File]::AppendAllText("$run\invalid\$zipName", 'bad')
& "$old\PomDesk.exe" reject "$run\invalid\$zipName" 'SHA-256'
[IO.File]::WriteAllText("$run\invalid\$zipName" + ':Zone.Identifier', "[ZoneTransfer]"+[char]10+'ZoneId=3')
& "$old\PomDesk.exe" reject "$run\invalid\$zipName" '互联网来源'
[IO.File]::WriteAllText("$next\NOTICE.txt", 'different')
New-TestPackage "$run\switch"
[IO.File]::WriteAllText("$next\NOTICE.txt", $next)
[void][IO.Directory]::CreateDirectory("$old\config")
foreach ($package in 'bridge','licensed') {
    & "$old\PomDesk.exe" reject-install "$run\$package\$zipName" '完整更新包'
}
New-TestPackage "$run\bad-doc" -Members ($legacy + $cli)
& "$old\PomDesk.exe" reject "$run\bad-doc\$zipName" 'LICENSE'
New-TestPackage "$run\bad-cli"
$sums = "$run\bad-cli\SHA256SUMS.txt"
[IO.File]::WriteAllLines($sums, [string[]]([IO.File]::ReadAllLines($sums) -notlike "*  $cli"))
& "$old\PomDesk.exe" reject "$run\bad-cli\$zipName" 'pomdesk-cli.exe 的 SHA-256'
[IO.File]::Copy("$next\$cli", "$run\saved.exe")
[IO.File]::Copy("$old\$cli", "$next\$cli", $true)
New-TestPackage "$run\wrong-version"
[IO.File]::Move("$run\saved.exe", "$next\$cli", $true)
& "$old\PomDesk.exe" reject-install "$run\wrong-version\$zipName" '命令行工具'
[IO.File]::Move("$old\$cli", "$run\saved.exe")
[IO.File]::WriteAllText("$old\$cli", 'personal')
& "$old\PomDesk.exe" reject-install "$release\$zipName" '命令行工具'
if ([IO.File]::ReadAllText("$old\$cli") -ne 'personal') { throw 'Unrelated CLI overwritten' }
[IO.File]::Move("$run\saved.exe", "$old\$cli", $true)
Write-Output 'PASS CLI downgrade, invalid document, missing CLI checksum, CLI version mismatch, unrelated CLI collision'
& "$old\PomDesk.exe" install "$run\switch\$zipName" $release
Write-Output 'PASS offline, invalid source, missing/extra/duplicate entries, path traversal, bad checksum, Internet zone, post-confirmation substitution'

foreach ($case in 'success','legacy','migration','from-license','crash','locked','locked-cli','hang') {
    $before = switch ($case) {
        { $_ -in 'migration','legacy','locked','crash' } { $legacy }
        'from-license' { $licensed }
        default { $files }
    }
    $after = if ($case -eq 'legacy') { $legacy } else { $files }
    $source = if ($case -eq 'legacy') { "$run\bridge" } else { $release }
    $success = $case -in 'success','legacy','migration','from-license'
    $app = "$run\$case"
    $config = [IO.Directory]::CreateDirectory("$app\config").FullName
    foreach ($file in $before) { [IO.File]::Copy("$old\$file", "$app\$file") }
    [IO.File]::WriteAllText("$app\personal.txt", 'keep')
    [IO.File]::WriteAllText("$config\layout.json", 'original')
    [IO.File]::WriteAllText("$config\settings.json", 'previous')
    [IO.File]::WriteAllText("$app\$case", 'yes')
    $lock = switch ($case) {
        'locked' { [IO.File]::OpenRead("$app\NOTICE.txt") }
        'locked-cli' { [IO.File]::OpenRead("$app\$cli") }
    }
    try {
        & "$app\PomDesk.exe" install "$source\$zipName"
        $backup = (Get-ChildItem -LiteralPath "$config\updates" -Directory).FullName
        $timer = [Diagnostics.Stopwatch]::StartNew()
        do {
            Start-Sleep -Milliseconds 100
            $state = [IO.File]::ReadAllText("$backup\status.txt")
            if ($timer.Elapsed.TotalSeconds -gt 45) { throw "Timeout in $case ($state) at $backup" }
        } until ($state.StartsWith('已') -and ($success -or [IO.File]::Exists("$app\restarted")))
    } finally { if ($lock) { $lock.Dispose() } }
    Assert-SameFiles $old $backup $before
    if ([IO.File]::ReadAllText("$app\personal.txt") -ne 'keep') { throw 'Personal file changed' }
    if ('试用说明.txt' -in $before -and '试用说明.txt' -notin $after) { Assert-SameFiles $old $app '试用说明.txt' }
    if ($success) {
        Assert-SameFiles $next $app $after
        if ($state -notlike '已更新*' -or [IO.File]::ReadAllText("$config\layout.json") -ne 'new') { throw $state }
    } else {
        Assert-SameFiles $old $app $before
        foreach ($file in $after) {
            if ($file -notin $before -and [IO.File]::Exists("$app\$file")) { throw "Unexpected $file after rollback" }
        }
        if ($state -notlike '已回滚*' -or [IO.File]::ReadAllText("$config\layout.json") -ne 'original' -or
            [IO.File]::ReadAllText("$config\settings.json") -ne 'previous' -or [IO.File]::Exists("$config\layout.bak") -or
            [IO.File]::Exists("$config\config.pending")) {
            throw "Rollback failed at $app"
        }
    }
    Write-Output "PASS $case $state"
}
Write-Output "Evidence $run"
