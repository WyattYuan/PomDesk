#Requires -Version 7.3
param([string]$Worker = "$PSScriptRoot\..\release\v1.0.10\pomdesk-updater.exe")
$ErrorActionPreference = 'Stop'
$PSNativeCommandUseErrorActionPreference = $true
$repo = [IO.Path]::GetFullPath("$PSScriptRoot\..")
$resourceCompiler = (Get-Command llvm-rc.exe,rc.exe -ErrorAction SilentlyContinue | Select-Object -First 1).Source
if (!$resourceCompiler) {
    $resourceCompiler = (Get-ChildItem "$([Environment]::GetFolderPath('ProgramFilesX86'))\Windows Kits\10\bin\*\x64\rc.exe" | Sort-Object FullName -Descending | Select-Object -First 1).FullName
}
if (!$resourceCompiler) { throw 'Windows SDK rc.exe or llvm-rc.exe required.' }
$lab = "$repo\target\update-lab"
$run = [IO.Directory]::CreateDirectory("$lab\$([guid]::NewGuid().ToString('N'))").FullName
$common = @('PomDesk.exe', 'pomdesk-settings.exe', 'NOTICE.txt')
$cli = 'pomdesk-cli.exe'
$updater = 'pomdesk-updater.exe'
$licensed = $common + 'LICENSE'
$withCli = $licensed + $cli
$files = $withCli + $updater
$legacy = $common + '试用说明.txt'
$zipName = 'PomDesk-v2.0.0-win-x64.zip'
$build = "$lab\fixture"
$release = "$run\本地包 [x]"
$old = "$run\old"
$next = "$run\next"
$beta = "$run\beta"
$current = "$run\current"
$workerVersion = [Diagnostics.FileVersionInfo]::GetVersionInfo([IO.Path]::GetFullPath($Worker)).ProductVersion
if ($workerVersion -notmatch '^\d+\.\d+\.\d+$') { throw 'Invalid updater version' }
foreach ($dir in $build,$old,$next,$release,$beta,$current) { [void][IO.Directory]::CreateDirectory($dir) }

# Reuse the real host protocol for self-replacement and rollback. A second
# path drives older package formats from outside the installation directory.
foreach ($file in 'update_files.rs','update_protocol.rs','updates.rs','version.rs') {
    [IO.File]::Copy("$repo\src\$file", "$build\$file", $true)
}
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
anyhow = "1"
tempfile = "3"
semver = "1"
serde = { version = "1", features = ["derive"] }
serde_json = "1"
windows = { version = "=0.62.2", features = ["Win32_Foundation", "Win32_System_Threading","Win32_Storage_FileSystem"] }
'@ -replace 'version = "1.0.0"', ('version = "' + $workerVersion + '"') | Set-Content -LiteralPath "$build\Cargo.toml"
@'
#[allow(dead_code)]
mod updates;
#[allow(dead_code)]
mod update_protocol;
mod update_files;
mod version;
use std::{env, fs, io::{BufRead, BufReader}, path::Path, process::{Command, Stdio}, time::Duration};
use windows::core::{Owned, HSTRING};
use windows::Win32::System::Threading::{OpenEventW, SetEvent, EVENT_MODIFY_STATE};

fn worker(action: &str, app: &Path, zip: &Path, current: &str) -> Command {
    let mut cmd = Command::new(app.parent().unwrap().join("pomdesk-updater.exe"));
    cmd.arg(action)
        .env("POMDESK_CURRENT", current)
        .env("POMDESK_ZIP", zip)
        .env("POMDESK_APP", app)
        .env_remove("POMDESK_SETUP")
        .env_remove("POMDESK_NEXT")
        .env_remove("POMDESK_INSTALL_PID")
        .env_remove("POMDESK_UPDATE_READY");
    cmd
}

fn main() -> Result<(), String> {
    let exe = env::current_exe().unwrap();
    let app = exe.parent().unwrap();
    let config = app.join("config");
    let args: Vec<_> = env::args().collect();
    match args.get(1).map(String::as_str) {
        Some("self-update") => {
            // Values inherited by the host must not affect its child commands.
            env::set_var("POMDESK_SETUP", "1");
            env::set_var("POMDESK_NEXT", "999.0.0");
            env::set_var("POMDESK_UPDATE_MANIFEST", "http://invalid.test/");
            assert!(updates::check().unwrap_err().to_string().contains("HTTPS"));
            let package = updates::inspect(Path::new(&args[2])).unwrap();
            assert!(package.confirmation().contains("2.0.0"));
            package.install(&config).unwrap();
        }
        Some("reject-helper") => {
            let err=updates::inspect(Path::new(&args[2])).err().unwrap();
            assert!(err.to_string().contains("更新器"), "{err}");
        }
        Some("reject-setup") => {
            let result = worker("install", app, Path::new(&args[2]), "1.0.0")
                .env("POMDESK_CONFIG", &config)
                .env("POMDESK_INSTALL_PID", std::process::id().to_string())
                .env("POMDESK_PIN", "0".repeat(64))
                .env("POMDESK_SETUP", "1")
                .env("POMDESK_NEXT", "2.0.0")
                .output().unwrap();
            let text = String::from_utf8(result.stdout).unwrap();
            assert!(!result.status.success() && text.contains("安装目录"), "{text}");
        }
        Some(action @ ("inspect" | "reject" | "install" | "reject-install")) => {
            let zip = Path::new(&args[2]);
            let current = args.get(4).map(String::as_str).unwrap_or("1.0.0");
            let output = worker("inspect", app, zip, current).output().unwrap();
            let text = String::from_utf8(output.stdout).unwrap();
            if action == "reject" {
                assert!(!output.status.success() && text.contains(&args[3]), "{text}");
                return Ok(());
            }
            assert!(output.status.success(), "{text}");
            let package: serde_json::Value = serde_json::from_str(&text).unwrap();
            if action == "inspect" {
                assert_eq!(package["version"], args[3]);
                return Ok(());
            }
            assert_eq!(package["version"], "2.0.0");
            if action == "install" && args.len() == 4 {
                for name in [zip.file_name().unwrap().to_str().unwrap(), "SHA256SUMS.txt"] {
                    fs::copy(Path::new(&args[3]).join(name), zip.with_file_name(name)).unwrap();
                }
            }
            let mut child = worker("install", app, zip, current)
                .env("POMDESK_CONFIG", &config)
                .env("POMDESK_INSTALL_PID", std::process::id().to_string())
                .env("POMDESK_PIN", package["sha256"].as_str().unwrap())
                .stdout(Stdio::piped())
                .spawn().unwrap();
            let mut first = String::new();
            BufReader::new(child.stdout.take().unwrap()).read_line(&mut first).unwrap();
            if args.len() == 4 {
                let expected = if action == "install" { "发生变化" } else { &args[3] };
                assert!(first.contains(expected), "{first}");
                assert!(!child.wait().unwrap().success());
            } else {
                assert_eq!(first.trim_end(), "READY");
                // The worker waits for this host to exit before replacing files.
                drop(child);
                if app.join("tamper").is_file() {
                    let stage=fs::read_dir(app).unwrap().flatten().find(|e| e.file_name().to_string_lossy().starts_with(".pomdesk-new-")).unwrap();
                    fs::write(stage.path().join("pomdesk-settings.exe"), "changed").unwrap();
                }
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
            let event = HSTRING::from(env::var("POMDESK_UPDATE_READY").unwrap());
            unsafe {
                let handle = Owned::new(OpenEventW(EVENT_MODIFY_STATE, false, &event).unwrap());
                SetEvent(*handle).unwrap();
            }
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
cargo clippy @flags --all-targets -- -D warnings
foreach ($dir in $old,$next,$beta,$current) {
    $version = if ($dir -eq $old) { '1.0.0' } elseif ($dir -eq $beta) { '2.0.0-beta.10' } elseif ($dir -eq $current) { $workerVersion } else { '2.0.0' }
    foreach ($helper in 'PomDesk.exe','pomdesk-settings.exe',$cli,$updater) {
        $rc = [IO.File]::ReadAllText("$build\version.rc").Replace('2.0.0', $version).Replace(
            'VALUE "ProductName"', "VALUE `"OriginalFilename`", `"$helper\0`"`n   VALUE `"ProductName`"")
        [IO.File]::WriteAllText("$build\helper.rc", $rc)
        & $resourceCompiler /fo "$dir\$helper.res" "$build\helper.rc"
        cargo rustc @flags -- -C "link-arg=$dir\$helper.res"
        [IO.File]::Copy("$target\debug\fixture.exe", "$dir\$helper")
    }
    foreach ($file in 'LICENSE','试用说明.txt','NOTICE.txt') { [IO.File]::WriteAllText("$dir\$file", $dir) }
}

function New-TestPackage([string]$Dir, [string]$Notice = 'NOTICE.txt', [string[]]$Members = $files,
    [string]$Source = $next, [string]$Name = $zipName) {
    [void][IO.Directory]::CreateDirectory($Dir)
    $zip = "$Dir\$Name"
    $archive = [IO.Compression.ZipFile]::Open($zip, 'Create')
    try {
        foreach ($file in $Members) {
            $entry = if ($file -eq 'NOTICE.txt') { $Notice } else { $file }
            [void][IO.Compression.ZipFileExtensions]::CreateEntryFromFile($archive, "$Source\$file", $entry)
        }
    } finally { $archive.Dispose() }
    $binaries = @($Members | Where-Object { $_.EndsWith('.exe') } | ForEach-Object { "$Source\$_" })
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

[IO.File]::Copy($Worker, "$run\$updater")
[IO.File]::Copy($Worker, "$current\$updater", $true)
New-TestPackage $release
& "$old\PomDesk.exe" reject-helper "$release\$zipName"
Write-Output 'PASS host rejects a mismatched updater before launch'
New-TestPackage "$run\bridge" -Members $legacy
New-TestPackage "$run\licensed" -Members $licensed
New-TestPackage "$run\with-cli" -Members $withCli
New-TestPackage "$run\portable" -Name 'PomDesk-Portable-x64.zip'
& "$old\PomDesk.exe" inspect "$run\portable\PomDesk-Portable-x64.zip" '2.0.0'
$betaName = 'PomDesk-v2.0.0-beta.10-win-x64.zip'
New-TestPackage "$run\preview" -Source $beta -Name $betaName
& "$old\PomDesk.exe" inspect "$run\preview\$betaName" '2.0.0-beta.10' '2.0.0-beta.9'
& "$old\PomDesk.exe" reject "$run\preview\$betaName" '版本' '2.0.0'
& "$old\PomDesk.exe" inspect "$release\$zipName" '2.0.0' '2.0.0-beta.10'
Write-Output 'PASS numeric beta ordering, no stable downgrade, beta to stable'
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
& "$old\PomDesk.exe" reject-setup "$release\$zipName"
Write-Output 'PASS setup rejected outside current user installation'
foreach ($package in 'bridge','licensed','with-cli') {
    & "$old\PomDesk.exe" reject-install "$run\$package\$zipName" '完整更新包'
}
New-TestPackage "$run\bad-doc" -Members ($legacy + $cli)
& "$old\PomDesk.exe" reject "$run\bad-doc\$zipName" 'LICENSE'
[IO.File]::Copy("$next\pomdesk-settings.exe","$run\settings-good.exe")
[IO.File]::Copy("$old\pomdesk-settings.exe","$next\pomdesk-settings.exe",$true)
New-TestPackage "$run\wrong-settings"
[IO.File]::Move("$run\settings-good.exe","$next\pomdesk-settings.exe",$true)
& "$old\PomDesk.exe" reject "$run\wrong-settings\$zipName" '设置中心版本'
New-TestPackage "$run\bad-cli"
$sums = "$run\bad-cli\SHA256SUMS.txt"
[IO.File]::WriteAllLines($sums, [string[]]([IO.File]::ReadAllLines($sums) -notlike "*  $cli"))
& "$old\PomDesk.exe" reject "$run\bad-cli\$zipName" 'pomdesk-cli.exe 的 SHA-256'
foreach ($helper in $cli,$updater) {
    $label = if ($helper -eq $cli) { '命令行工具' } else { '更新器' }
    [IO.File]::Copy("$next\$helper", "$run\saved.exe")
    [IO.File]::Copy("$old\$helper", "$next\$helper", $true)
    New-TestPackage "$run\wrong-$helper"
    [IO.File]::Move("$run\saved.exe", "$next\$helper", $true)
    & "$old\PomDesk.exe" reject "$run\wrong-$helper\$zipName" $label
    [IO.File]::Move("$old\$helper", "$run\saved.exe")
    [IO.File]::WriteAllText("$old\$helper", 'personal')
    & "$old\PomDesk.exe" reject-install "$release\$zipName" $label
    if ([IO.File]::ReadAllText("$old\$helper") -ne 'personal') { throw "Unrelated $helper overwritten" }
    [IO.File]::Move("$run\saved.exe", "$old\$helper", $true)
}
Write-Output 'PASS incomplete upgrades, invalid document, missing CLI checksum, helper version mismatch and name collisions'
& "$old\PomDesk.exe" install "$run\switch\$zipName" $release
Write-Output 'PASS missing/extra/duplicate entries, path traversal, bad checksum, Internet zone, post-confirmation substitution'

foreach ($case in 'self-update','self-rollback','success','legacy','licensed','with-cli','migration','from-license','from-cli','crash','locked','locked-cli','locked-updater','tamper','hang') {
    $before = switch ($case) {
        { $_ -in 'migration','legacy','locked','crash' } { $legacy }
        { $_ -in 'from-license','licensed' } { $licensed }
        { $_ -in 'from-cli','with-cli' } { $withCli }
        default { $files }
    }
    $after = if ($case -in 'legacy','licensed','with-cli') { $before } else { $files }
    $source = switch ($case) {
        'legacy' { "$run\bridge" }
        { $_ -in 'licensed','with-cli' } { "$run\$case" }
        default { $release }
    }
    $success = $case -in 'self-update','success','legacy','licensed','with-cli','migration','from-license','from-cli'
    $app = "$run\app-$case"
    $config = [IO.Directory]::CreateDirectory("$app\config").FullName
    $selfUpdate = $case -in 'self-update','self-rollback'
    $baseline = if ($selfUpdate) { $current } else { $old }
    if ($case -eq 'self-rollback') { [IO.File]::WriteAllText("$app\crash", 'yes') }
    foreach ($file in $before) { [IO.File]::Copy("$baseline\$file", "$app\$file") }
    [IO.File]::WriteAllText("$app\personal.txt", 'keep')
    [IO.File]::WriteAllText("$config\layout.json", 'original')
    [IO.File]::WriteAllText("$config\settings.json", 'previous')
    [IO.File]::WriteAllText("$app\$case", 'yes')
    $lock = switch ($case) {
        'locked' { [IO.File]::OpenRead("$app\NOTICE.txt") }
        'locked-cli' { [IO.File]::OpenRead("$app\$cli") }
        'locked-updater' { [IO.File]::OpenRead("$app\$updater") }
    }
    try {
        $action = if ($selfUpdate) { 'self-update' } else { 'install' }
        $archive = if ($case -in 'self-update','self-rollback','success','crash','locked-updater') {
            "$run\portable\PomDesk-Portable-x64.zip"
        } else { "$source\$zipName" }
        & "$app\PomDesk.exe" $action $archive
        $backup = (Get-ChildItem -LiteralPath "$config\updates" -Directory).FullName
        $timer = [Diagnostics.Stopwatch]::StartNew()
        do {
            Start-Sleep -Milliseconds 100
            $state = [IO.File]::ReadAllText("$backup\status.txt")
            if ($state.StartsWith('更新中断')) { throw "Update interrupted in $case ($state)" }
            if ($timer.Elapsed.TotalSeconds -gt 45) { throw "Timeout in $case ($state) at $backup" }
        } until ($state.StartsWith('已') -and ($success -or [IO.File]::Exists("$app\restarted")))
    } finally { if ($lock) { $lock.Dispose() } }
    Assert-SameFiles $baseline $backup $before
    if ([IO.File]::ReadAllText("$app\personal.txt") -ne 'keep') { throw 'Personal file changed' }
    if ('试用说明.txt' -in $before -and '试用说明.txt' -notin $after) { Assert-SameFiles $baseline $app '试用说明.txt' }
    if ($success) {
        Assert-SameFiles $next $app $after
        if ($state -notlike '已更新*' -or [IO.File]::ReadAllText("$config\layout.json") -ne 'new') { throw $state }
    } else {
        if ($case -in 'self-rollback','crash','hang' -and $state -notlike '*启动失败或超时*') { throw "Unexpected failure in $case ($state)" }
        if ($case -eq 'tamper' -and $state -notlike '*发生变化*') { throw "Missing staged content check ($state)" }
        if ($case -like 'locked*' -and $state -notlike '*无法替换*') { throw "Unexpected failure in $case ($state)" }
        Assert-SameFiles $baseline $app $before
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
