# Build and test PomDesk

Use PowerShell 7 on Windows, the x64 MSVC build tools, Windows SDK and Rust via rustup (`stable-x86_64-pc-windows-msvc` with rustfmt and Clippy). The development setup uses Scoop-managed rustup. The build uses `embed-resource` and the SDK resource compiler. PowerShell is only required for developer scripts. Run from the repository root.

```powershell
./build.ps1 -Check -WithDriver -Package
```

This checks formatting, runs tests and Clippy for the host and CLI, Settings, and the standalone updater, and writes `PomDesk-v1.0.10-win-x64.zip` and `SHA256SUMS.txt` to `release/v1.0.10/`. The ZIP contains `PomDesk.exe`, `pomdesk-settings.exe`, `pomdesk-cli.exe`, `pomdesk-updater.exe`, `NOTICE.txt` and `LICENSE`. The drag-and-drop driver stays in the build tree. Add `-Offline` if dependencies are cached. Add `-LegacyBridge` to also build a ZIP in `legacy-bridge/` for older updaters that require the previous four-file layout. The bridge omits the CLI and updater. To enable them, extract the full matching release into a fresh directory.

For additional package checks, run the following in a test session. The mixed-DPI case needs two monitors at different scales.

```powershell
python tools/third-party-notices.py --check
python tools/check-cli.py release/v1.0.10
./tools/update-lab.ps1
$env:CARGO_TARGET_DIR = (Resolve-Path './target/v0.2').Path
$env:POMDESK_PACKAGE_DIR = (Resolve-Path './release/v1.0.10').Path
cargo test --locked --test package -- --ignored --nocapture --test-threads=1
./tools/verify-rc.ps1
./tools/check-tab-spacing.ps1
foreach ($case in 'recover','organize','performance') {
    ./tools/check.ps1 -Test $case -Offscreen -Renderer d2d -BinDir release/v1.0.10 -OutDir "evidence/v1.0.10/$case"
}
```

For Settings checks, build a separate snapshot-enabled editor in `release/qa-v1/`. These checks use isolated sample profiles.

```powershell
./build.ps1 -WithDriver -EditorLab
./tools/check-settings.ps1
./tools/check-settings-sync.ps1
./tools/check-layout.ps1 -Capture
```

## Update verification

`tools/update-lab.ps1` uses PowerShell 7.3+, a cached Cargo toolchain and either Windows SDK `rc.exe` or `llvm-rc.exe`. It builds synthetic hosts under `target/update-lab/`, reuses the production client for self-replacement and checks file hashes, failed starts, timeouts, locked files and rollback. It does not replace a running desktop instance. A single-monitor skip in `tests/package.rs` does not verify a mixed-DPI move.

The Settings check is manual. It reads the latest stable GitHub Release and selects `PomDesk-Portable-x64.zip` or `PomDesk-Setup-x64.exe`. Online packages require a release digest or `SHA256SUMS.txt`, plus a trusted Authenticode certificate matching the running host for each downloaded executable. Unsigned developer builds cannot complete this path. `POMDESK_UPDATE_MANIFEST` can point to a separate HTTPS endpoint returning only `version` and `sha256`. This override only reports version information.

For a trusted local portable build, keep the versioned ZIP and its generated `SHA256SUMS.txt` together. The updater rejects Internet-marked files, mismatched checksums, unrelated helpers and downgrades. It rechecks the confirmed digest before signalling readiness. Program and configuration backups and `status.txt` remain in the profile's `updates` folder. The rollback tests cover the portable files and settings. Windows installer registration needs separate validation.
