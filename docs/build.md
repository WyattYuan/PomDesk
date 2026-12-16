# Build and test PomDesk

Use PowerShell 7 on Windows, the x64 MSVC build tools, Windows SDK and Rust via rustup (`stable-x86_64-pc-windows-msvc` with rustfmt and Clippy). The development setup uses Scoop-managed rustup. Make either `llvm-rc.exe` or the SDK's `rc.exe` available on PATH. Run from the repository root.

```powershell
./build.ps1 -Check -WithDriver -Package
```

This checks formatting, runs tests and Clippy for both Rust projects, and writes `PomDesk-v1.0.10-win-x64.zip` and `SHA256SUMS.txt` to `release/v1.0.10/`. The ZIP excludes the drag-and-drop test driver. Add `-Offline` if dependencies are cached. Add `-LegacyBridge` to also build a ZIP in `legacy-bridge/` for older updaters that require the previous file list.

For additional package checks, run the following in a test session. The mixed-DPI case needs two monitors at different scales.

```powershell
$env:POMDESK_PACKAGE_DIR = (Resolve-Path './release/v1.0.10').Path
cargo test --locked --test package -- --ignored --test-threads=1
./tools/verify-rc.ps1
./tools/check-tab-spacing.ps1
```

For Settings checks, build a separate snapshot-enabled editor in `release/qa-v1/`. These checks use isolated sample profiles.

```powershell
./build.ps1 -WithDriver -EditorLab
./tools/check-settings.ps1
./tools/check-settings-sync.ps1
```
