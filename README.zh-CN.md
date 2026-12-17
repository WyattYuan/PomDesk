# PomDesk

[English](README.md) · 简体中文

PomDesk 在 Windows 11 x64 桌面上用盒子整理文件。你可以把已有文件夹映射为盒子，在原位置浏览文件，也可以把文件移入普通盒子的独立收纳目录。

<p align="center">
  <img src="docs/screenshots/projects.png" width="65%" alt="带多个标签的设计项目文件盒子">
  <img src="docs/screenshots/notes.png" width="33.88%" alt="带勾选项的本周计划">
</p>

## 开始使用

1. 到[官方发布页](https://github.com/WyattYuan/PomDesk/releases)选择安装版或完整便携版，按照[下载与校验说明](docs/downloads.md)核对文件。运行安装程序，或将完整便携包解压到新目录。
2. 安装完成时保留「立即启动 PomDesk」或在便携目录双击 `PomDesk.exe`，然后单击托盘图标打开设置中心。
3. 在「盒子管理」中点「＋ 新建盒子」。每行的「设置」可调整该盒子的外观和交互，「···」提供重命名、修改映射路径等操作。

### 命令行

安装版默认把程序目录加入当前用户的 PATH。便携版可在「设置中心 → 常规 → 系统」开启「将 pomdesk-cli 添加到 PATH」。更改后重启终端或 Agent。启动 PomDesk 后，可用这些只读 [CLI 命令](docs/cli.md) 查看状态和收纳计划。

```powershell
pomdesk-cli status
pomdesk-cli box list
pomdesk-cli collect preview
```

命令默认输出 JSON。执行收纳计划会直接移动文件，命令行不会再弹窗确认，请在执行前核对计划。

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/screenshots/settings-dark.png">
  <img src="docs/screenshots/settings-light.png" width="100%" alt="设置中心常规页中的 pomdesk-cli 用户 PATH 开关">
</picture>

## 整理文件

| 操作 | 效果 |
| --- | --- |
| 托盘右键 → 整理桌面 | 只排列盒子外的桌面图标，文件留在原处。 |
| 托盘右键 → 收纳桌面文件 | 按规则预览收纳结果，核对目标目录、勾选并确认后才移动。 |
| 拖入普通盒子 | 默认移动原件。收纳根目录默认为 `%USERPROFILE%\PomDeskFiles`。 |
| 映射已有文件夹 | 直接显示原目录内容。在盒子里操作文件会影响原目录。 |

### 常用操作

- 拖动标题移动盒子，拖边缘调整大小，按住 Shift 暂停吸附。将标题拖到另一个标题上，看到合并预览后松手即可合并。拖出页签可拆分。
- 双击盒内文件夹进入，双击盒内空白处返回上一级。双击标题中的文件夹图标，在资源管理器打开当前目录。重启后从根目录开始浏览。
- 双击桌面空白处隐藏盒子和图标，再次双击恢复。可在「交互」中关闭此手势。
- 在设置中心按 Ctrl+F 搜索设置项。普通偏好自动保存，滑块拖动时实时预览，松手后保存。规则编辑和重命名需在对应区域确认。

### 桌面右键菜单

安装向导默认勾选「添加桌面右键菜单」，可取消。使用便携版时，在解压目录中运行 `.\PomDesk.exe --register-desktop-menu`，为当前用户添加 **PomDesk** 子菜单。右键单击桌面空白处，选择「显示更多选项」即可找到。运行 `.\PomDesk.exe --unregister-desktop-menu` 可移除菜单。

### 退出、升级与移除

- **退出**时右键单击托盘图标，选择「退出」，或运行 `.\PomDesk.exe --quit`。
- **检查更新**可在「设置中心 → 关于」中操作。下载和安装前会分别确认。在线更新需要签名版本，内置更新器无需 PowerShell。使用可信的本地绿色版构建时，将 ZIP 与构建生成的 `SHA256SUMS.txt` 放在同一目录，在「从本地更新」选择 ZIP。
- **手动升级**时先退出 PomDesk，将新版解压到新目录并启动。若已启用登录启动或桌面菜单，请更新启动路径或重新注册菜单。
- **安装版**可运行新版安装程序升级，或在 Windows「设置 → 应用 → 安装的应用」中卸载。卸载后会保留配置和收纳文件。
- **移除便携版**前关闭已启用的 PATH 开关和登录启动，移除已注册的桌面菜单。退出后只删除程序目录，保留收纳目录。

## 许可

[Apache-2.0](LICENSE) · [项目声明](NOTICE) · [第三方依赖](THIRD-PARTY-NOTICES.txt) · [界面资源](settings-app/NOTICE.txt)
