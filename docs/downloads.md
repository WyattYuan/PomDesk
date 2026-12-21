# 下载与校验 · Downloads

[GitHub Releases](https://github.com/WyattYuan/PomDesk/releases) · Windows 11 x64 · [1.0.14 release notes](releases/v1.0.14.md)

## 中文

从同一条正式发布记录下载所选附件和 `SHA256SUMS.txt`。GitHub 自动生成的 Source code 压缩包仅含源码。1.0.14 文件未签名，Windows 可能提示发布者未知。只使用可信来源。校验值用于发现损坏，无法证明发布者身份。

| 文件 | 用途 |
| --- | --- |
| `PomDesk-1.0.14-windows-x64-installer.exe` | **推荐**。当前用户安装或覆盖升级。默认安装在 `%LOCALAPPDATA%\Programs\PomDesk`。创建开始菜单入口，桌面快捷方式可选。 |
| `PomDesk-1.0.14-windows-x64-portable.zip` | 完整便携版，解压至空目录，保留全部六个文件。 |

安装向导跟随 Windows 显示语言和明暗模式。可用 `/LANG=zhCN`、`/LANG=zhTW` 或 `/LANG=english` 指定语言。首次安装默认勾选桌面右键菜单和用户 PATH，桌面快捷方式和登录启动可按需勾选。保留「立即启动 PomDesk」并点击「完成」即可启动。

安装版默认将程序目录添加到当前用户的 PATH。在「设置中心 → 常规 → 系统」关闭后，后续升级会保留选择。便携版默认关闭，若已开启，请在移动或删除便携目录前关闭。更改后重启终端或 Agent。

退出旧版并备份 `%LOCALAPPDATA%\PomDesk\v0.2` 与重要文件后再升级。安装版用安装程序升级。便携版将新版解压到新目录，确认设置和收纳目录正常后再移除旧程序。切换目录后，检查登录启动与桌面菜单。不要删除映射文件夹或收纳目录。

运行下面的 PowerShell 命令，按实际文件名修改第一行，核对输出与清单的同名记录。也可用其他 SHA-256 工具。运行 PomDesk 无需 PowerShell 7。带互联网来源标记的 ZIP 不能用作可信本地更新包，请保留系统安全标记。未签名版本请手动升级。从 1.0.13 或更早版本升级时，请直接从发布页下载新包，旧更新器无法识别新版文件名。

## English

Download one asset and `SHA256SUMS.txt` from the same official release. GitHub's automatic source archives contain source code. These Windows x64 files are unsigned. A matching digest detects corruption and cannot authenticate a publisher.

- **Setup** (recommended) installs for your account under `%LOCALAPPDATA%\Programs\PomDesk` with a Start menu entry and optional desktop shortcut. Setup follows the Windows display language and theme. It enables the desktop menu and user PATH by default. The desktop shortcut and login startup are optional. Leave **Launch PomDesk now** checked to start the app on Finish. Use Setup again for an in-place upgrade.
- **Portable** contains four programs, the license and notices. Extract all six files to a fresh folder.

Setup adds the program directory to your user PATH by default. If you turn it off in General settings, upgrades respect that choice. For portable builds, turn the switch off before moving or deleting the folder if you enabled it. Restart your terminal or agent after changes.

Exit the old app and back up `%LOCALAPPDATA%\PomDesk\v0.2` and any important data first. After moving the portable build, check the login startup path and desktop menu. Keep mapped folders and collected files when removing program files. Use manual upgrades for unsigned builds. For 1.0.13 and earlier, download the new package manually from Releases. Older updaters do not recognize the versioned filenames. Keep Windows security markings intact. The local updater rejects Internet-marked archives.

Compare the SHA-256 output with the entry for the exact filename. Substitute the selected asset's name in the first line. Any SHA-256 utility works. Running the app requires no PowerShell installation.

```powershell
$file = 'PomDesk-1.0.14-windows-x64-installer.exe'
Get-FileHash -Algorithm SHA256 -LiteralPath $file
Select-String -Path ./SHA256SUMS.txt -SimpleMatch "  $file"
```
