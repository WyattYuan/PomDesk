# Build and test PomDesk

Use PowerShell 7 on Windows, the x64 MSVC build tools, Windows SDK and Rust via rustup (`stable-x86_64-pc-windows-msvc` with rustfmt and Clippy). The development setup uses Scoop-managed rustup. The build uses `embed-resource` and the SDK resource compiler. PowerShell is only required for developer scripts. Run from the repository root.

```powershell
./build.ps1 -Check -WithDriver -Package
```

This checks formatting, runs tests and Clippy for the host and CLI, Settings, and the standalone updater, and writes `PomDesk-1.0.14-windows-x64-portable.zip` and `SHA256SUMS.txt` to `release/v1.0.14/`. The ZIP contains `PomDesk.exe`, `pomdesk-settings.exe`, `pomdesk-cli.exe`, `pomdesk-updater.exe`, `NOTICE.txt` and `LICENSE`. The drag-and-drop driver stays in the build tree. Add `-Offline` if dependencies are cached.

For additional package checks, run the following in a test session. The mixed-DPI case needs two monitors at different scales.

```powershell
python tools/third-party-notices.py --check
python tools/check-cli.py release/v1.0.14
./tools/update-lab.ps1
$env:CARGO_TARGET_DIR = (Resolve-Path './target/v0.2').Path
cargo test --locked --bin PomDesk shell_folder_copies_while -- --ignored --nocapture
cargo test --locked --bin PomDesk native_menu_cancels_on_private_desktop -- --ignored --nocapture
$env:POMDESK_PACKAGE_DIR = (Resolve-Path './release/v1.0.14').Path
cargo test --locked --test package -- --ignored --nocapture --test-threads=1
./tools/verify-rc.ps1
./tools/check-tab-spacing.ps1
foreach ($case in 'recover','organize','performance') {
    ./tools/check.ps1 -Test $case -Offscreen -Renderer d2d -BinDir release/v1.0.14 -OutDir "evidence/v1.0.14/$case"
}
```

The regular host suite holds a file worker open while another box repaints and renames a sample file. The two additional Shell tests above use a temporary 16 MiB file and a private desktop for the context menu. They do not require a USB drive. To check the hardware path, use a disposable Windows profile and sample files on a removable drive. Drag from a box to Explorer, scroll and select in another box before the progress window closes, then compare the original and copied files. Repeat with cancellation and check that the source remains intact.

For Settings checks, build a separate snapshot-enabled editor in `release/qa-v1/`. These checks use isolated sample profiles.

```powershell
./build.ps1 -WithDriver -EditorLab
./tools/check-settings.ps1
./tools/check-settings-sync.ps1
./tools/check-layout.ps1 -Capture
```

## Update verification

`tools/update-lab.ps1` uses PowerShell 7.3+, a cached Cargo toolchain and either Windows SDK `rc.exe` or `llvm-rc.exe`. It builds synthetic hosts under `target/update-lab/`, reuses the production client for self-replacement and checks file hashes, failed starts, timeouts, locked files and rollback. It does not replace a running desktop instance. A single-monitor skip in `tests/package.rs` does not verify a mixed-DPI move.

The Settings check is manual. It reads the latest stable GitHub Release and selects `PomDesk-<version>-windows-x64-installer.exe` or `PomDesk-<version>-windows-x64-portable.zip`. It accepts the previous fixed names as a fallback. Online packages require a release digest or `SHA256SUMS.txt`, plus a trusted Authenticode certificate matching the running host for each downloaded executable. Unsigned developer builds cannot complete this path. `POMDESK_UPDATE_MANIFEST` can point to a separate HTTPS endpoint returning only `version` and `sha256`. This override only reports version information.

For a trusted local portable build, keep the full ZIP and its generated `SHA256SUMS.txt` together. The updater rejects Internet-marked files, mismatched checksums, unrelated helpers and downgrades. It rechecks the confirmed digest before signalling readiness. Program and configuration backups and `status.txt` remain in the profile's `updates` folder. The rollback tests cover the portable files and settings. Windows installer registration needs separate validation.

## Windows release candidate

Use PowerShell 7.4+, Python 3.11+ and the tools above. The compiler helper downloads a pinned, signed Inno Setup 6.7.4 compiler in portable mode under `target/`. To reuse an existing compiler, pass its path instead. Start with a clean checkout. Run the package checks on a Windows desktop session with isolated data.

```powershell
./tools/get-inno.ps1
./tools/build-release.ps1 -Compiler ./target/inno6/ISCC.exe -Tag v1.0.14
./tools/draft-release.ps1
```

The release script checks the three Cargo versions and all four program resources, runs the locked checks, verifies the notices and writes the installer, portable ZIP and shared `SHA256SUMS.txt` to `dist/`. Only publish these three files. See the [download guide](downloads.md).

The opt-in download test serves the actual files over loopback HTTP, checks SHA-256, rejects tampering and verifies rejection of unsigned payloads. It exercises neither a live GitHub asset redirect nor successful Authenticode validation. For a signed build, sign all four programs with the same trusted code-signing certificate before building the archives, sign Setup, regenerate hashes and repeat validation with a signed previous version. The current workflow produces unsigned builds only.

The installer uses Inno Setup 6.7.4 with the built-in English messages and the [Simplified and Traditional Chinese translations](https://jrsoftware.org/files/istrans/) under `installer/lang/`. Their original credits and [Inno Setup license](../installer/lang/license.txt) are retained. The task names for unattended installation are `desktopicon`, `desktopmenu`, `startup` and `clipath`. Use `/MERGETASKS="startup,!desktopmenu"` to enable login startup and disable the menu. Silent installs skip the launch action.

To exercise the installer without touching a user's installation, supply the extracted 1.0.13 portable ZIP with all six files.

```powershell
./tools/test-installer.ps1 -Compiler ./target/inno6/ISCC.exe -PreviousSource ./release/v1.0.13
```

This compiles test installers with unique app IDs, paths and registry keys. It rebuilds the host with temporary registry paths for the PATH checks. It checks the 1.0.13 layout, in-place upgrade, repair, downgrade refusal, fresh install, uninstall, shortcut placement, preservation of sample data and ownership of startup and PATH entries. Live Explorer registration is disabled in this fixture. Test the unmodified installer in a disposable Windows user profile before claiming full shell integration coverage.

For mixed-DPI recovery tests, create an empty `lab/restore` directory next to the Settings executable. On a private desktop use `pomdesk-settings.exe --lab --layout-file "ABSOLUTE_PATH_TO_BIN\lab\restore\editor-window.json"`. Move and close the window, then repeat the same command. Without an explicit lab layout, the standalone editor intentionally starts at the default location.

## Draft workflow

`tools/draft-release.ps1` validates the local release without contacting GitHub. The optional `-Create` switch requires an authenticated GitHub CLI and a clean commit already on the official public main branch. Run it from the tested tree to retain the exact local attachments. The manual GitHub Actions workflow builds fresh attachments on Windows and creates a draft only. Recheck the hashes of any rebuild. Choose one route to avoid duplicate drafts. Neither route pushes source, creates a public release, or runs on a tag push.
