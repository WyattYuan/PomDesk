# PomDesk

English · [简体中文](README.zh-CN.md)

PomDesk groups files into resizable, tabbed boxes on the Windows 11 x64 desktop. Pin an existing folder to browse it in place, or move files into a box with its own storage folder. Windows still handles selection and context menus outside the boxes.

## Getting started

1. Extract the ZIP into a new folder.
2. Start `PomDesk.exe`. Click its notification area icon to open Settings (设置中心).
3. Select 盒子管理 → ＋ 新建盒子 to create a box. Use 设置 on its row to change its appearance or behavior. The ··· menu includes rename and folder options.

## Organizing files

| Action | Effect |
| --- | --- |
| Right-click the tray icon → 整理桌面 | Rearranges desktop icons outside the boxes. Files stay where they are. |
| Right-click the tray icon → 收纳桌面文件 | Previews rule matches. Review the destinations and confirm which files to move. |
| Drop files into a regular box | Moves the originals by default. The default storage root is `%USERPROFILE%\PomDeskFiles`. |
| Map an existing folder | Displays its contents in place. File operations affect the original folder. |

### Everyday controls

- Drag a title to move a box or an edge to resize it. Hold Shift to suspend snapping. Hover one title over another until the merge preview appears, then release. Drag a tab out to split it off.
- Double-click a folder to enter it, empty space inside the box to go up, or the folder icon in the title to open Explorer. Each box starts at its root after a restart.
- Double-click empty desktop space to hide or restore boxes and desktop icons. Disable this gesture under 交互.
- Press Ctrl+F in Settings to find a control. Preferences save automatically. Sliders preview while dragging and save on release. Confirm rule edits and renames in their editors.

### Optional desktop menu

Run `.\PomDesk.exe --register-desktop-menu` from the extracted folder to add a per-user **PomDesk** submenu. Right-click the desktop and select **Show more options** to find it. Run `.\PomDesk.exe --unregister-desktop-menu` to remove it.

### Exit, upgrade or remove

- **Exit** from the tray menu (退出) or run `.\PomDesk.exe --quit`.
- **Check for updates** in Settings → 关于 → 检查更新. PomDesk asks before downloading and installing. Online upgrades require signed builds. The bundled updater runs without PowerShell. For trusted local portable builds, select the ZIP in 从本地更新 with its generated `SHA256SUMS.txt` beside it.
- **Upgrade manually** by exiting PomDesk, extracting the ZIP into a new folder and starting the new copy. Update the startup path and register the desktop menu again if enabled.
- **Remove** by disabling login startup, unregistering the desktop menu if enabled, then exiting PomDesk and deleting only its program folder. Keep your storage folders.

## License

[Apache-2.0](LICENSE) · [Attribution](NOTICE) · [Dependencies](THIRD-PARTY-NOTICES.txt) · [UI assets](settings-app/NOTICE.txt)
