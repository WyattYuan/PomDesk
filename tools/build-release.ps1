#Requires -Version 7.4
[CmdletBinding()]
param([string]$Tag, [switch]$Offline, [string]$Compiler)

$ErrorActionPreference = 'Stop'
$PSNativeCommandUseErrorActionPreference = $true
$originalToolchain = $env:RUSTUP_TOOLCHAIN
$originalPath = $env:Path
Push-Location (Split-Path $PSScriptRoot -Parent)
try {
    function Get-PackageVersion([string]$Manifest) {
        $line = Select-String -LiteralPath $Manifest -Pattern '^version\s*=\s*"(\d+\.\d+\.\d+)"\s*$'
        if (@($line).Count -ne 1) { throw "Expected one package version in $Manifest" }
        $line.Matches[0].Groups[1].Value
    }

    $version = Get-PackageVersion 'Cargo.toml'
    if ((Get-PackageVersion 'settings-app/Cargo.toml') -cne $version -or (Get-PackageVersion 'updater/Cargo.toml') -cne $version) { throw 'Package versions differ.' }
    if ($PSBoundParameters.ContainsKey('Tag') -and $Tag -cne "v$version") {
        throw "Expected tag v$version, received $Tag"
    }
    if (!$Compiler) { $Compiler = (Get-Command ISCC.exe -ErrorAction Stop).Source }
    $Compiler = (Resolve-Path -LiteralPath $Compiler).Path
    if (!(Get-Command llvm-rc.exe, rc.exe -ErrorAction SilentlyContinue)) {
        $env:Path = "$env:ProgramFiles\LLVM\bin;$env:Path"
    }
    $env:RUSTUP_TOOLCHAIN = 'stable-x86_64-pc-windows-msvc'
    if (!$Offline) { rustup toolchain install $env:RUSTUP_TOOLCHAIN --profile minimal --component rustfmt,clippy }
    $source = Join-Path $PWD "release/v$version"
    ./build.ps1 -Check -Offline:$Offline -Package -LegacyBridge -OutputDirectory $source
    python tools/third-party-notices.py --check
    ./tools/assemble-release.ps1 -Source $source -Version $version -Compiler $Compiler
    $previous = $env:POMDESK_DIST, $env:POMDESK_BIN, $env:CARGO_TARGET_DIR
    try {
        $env:POMDESK_DIST = (Resolve-Path dist).Path
        $env:POMDESK_BIN = $source
        $env:CARGO_TARGET_DIR = (Resolve-Path target/v0.2).Path
        $sysroot = rustc --print sysroot
        $revision = ((rustc -vV | Select-String '^commit-hash: ').Line -split ' ')[1]
        $originalFlags = $env:CARGO_ENCODED_RUSTFLAGS
        try {
            $flags = @("--remap-path-prefix=$sysroot\lib\rustlib\src\rust=/rustc/$revision")
            if ($env:CARGO_HOME) { $flags += "--remap-path-prefix=$env:CARGO_HOME\registry=/cargo" }
            $env:CARGO_ENCODED_RUSTFLAGS = $flags -join [char]31
            cargo test --offline --locked --release --manifest-path updater/Cargo.toml release_download -- --ignored --nocapture
        } finally { $env:CARGO_ENCODED_RUSTFLAGS = $originalFlags }
    } finally {
        $env:POMDESK_DIST, $env:POMDESK_BIN, $env:CARGO_TARGET_DIR = $previous
    }
} finally {
    $env:RUSTUP_TOOLCHAIN = $originalToolchain
    $env:Path = $originalPath
    Pop-Location
}
