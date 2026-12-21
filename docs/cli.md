# PomDesk CLI

Setup adds the program folder to the current user’s PATH by default. Toggle it in Settings → General (常规) → System (系统), then restart your terminal or agent. The portable edition is opt-in. The examples below also work from the program directory without PATH changes. The client uses a local named pipe scoped to the current user and Windows session. It accepts no network connections. `schema`, `--help` and `--version` work offline. The [PomDesk Agent Skill](../skills/pomdesk/SKILL.md) is optional.

## 中文速查

安装版默认加入用户 PATH，便携版可在「设置中心 → 常规 → 系统」中开启。重启终端或 Agent 后可直接运行 `pomdesk-cli`。未启用时，在程序目录运行 `.\pomdesk-cli.exe`。先启动同一用户会话中的 PomDesk。离线可用 `--help`、`--version` 和 `schema --json`。

| 目的 | 命令 |
| --- | --- |
| 查看状态、盒子和文件 | `status`、`box list`、`file list --id 1 --limit 50` |
| 读取配置与规则 | `config get`、`rule list` |
| 创建或列出配置备份 | `backup create`、`backup list` |
| 预演并按计划收纳 | `collect preview` 返回计划，确认目标后用 `collect apply --plan ID` 执行 |
| 撤销布局操作 | `box undo` 用于盒子布局，`desktop undo` 用于命令行桌面排列 |

把示例中的标识换成当前实例返回的值。收纳计划只保留最新一份，五分钟或重启后失效。命令行不会二次确认。收纳中途失败，已经移动的文件仍在目标位置。配置备份和布局撤销不能恢复文件内容。超时后先核对结果，避免重复移动。

## Examples

Examples use PowerShell syntax. The CLI also accepts arguments directly from a process launcher.

```powershell
.\pomdesk-cli.exe --help
.\pomdesk-cli.exe schema --json
.\pomdesk-cli.exe status
.\pomdesk-cli.exe box list
.\pomdesk-cli.exe file list --id 1 --limit 50
.\pomdesk-cli.exe box create --name Projects --path D:\Projects
.\pomdesk-cli.exe box set --id 1 --patch '{"active":0,"rect":{"x":40,"y":60,"w":540}}'
.\pomdesk-cli.exe theme set --id 1 --patch '{"icon_size":48}'
.\pomdesk-cli.exe config set --patch '{"snap":true}'
.\pomdesk-cli.exe rule list
.\pomdesk-cli.exe backup create
.\pomdesk-cli.exe collect preview
```

## Contract

Commands emit one UTF-8 JSON object by default. `--json` is explicit and optional. `--help` and `--version` print text. `schema_version` identifies the response format. Success includes `ok: true` and `data`. Failures include `ok: false` and `error.code`. Use the code for automation. Responses are limited to 4 MiB. The client waits up to 120 seconds including queue time.

| Exit | Meaning |
| --- | --- |
| 0 | Success |
| 1 | Operation or connection failed |
| 2 | Invalid input |
| 3 | Busy, conflict or stale plan |
| 4 | Batch stopped, inspect per-item results |

Use the current box ID, even when two titles are identical. Tab indices start at zero and may change after reordering. Placement uses DIP relative to the work area of a display from `status`. `box undo` shares the desktop layout undo stack. It preserves managed folders and their files. `desktop arrange` only changes icon positions. `desktop undo` checks display topology and icon identity before restoring the last CLI arrangement.

`config set` accepts the preferences listed in `schema`. `theme set` accepts style keys from `config get` under `defaults`. With `--id`, setting an override to `null` restores inheritance. `rule set` accepts fields from `rule list`. An `entries` array replaces the entire ordered list. A successful change returns `backup_id`. `backup list` and `backup restore --id ID` operate on configuration snapshots. They cannot restore file contents.

## Collection

The user and their agent decide when to execute. CLI operations never wait for interactive confirmation. The tray and desktop menu keep their existing confirmation flow.

`collect preview` scans desktop files against current rules without moving them. Inspect `items` and `skipped`. `collect apply --plan ID` executes all items in that plan. The latest pending plan expires after five minutes or a host restart. Conflicts or changes to source identity, layout or rules invalidate the plan. The worker stops at the first unsuccessful item. Already completed moves remain in place. The host caches the last eight completed results for retries with the same plan ID. A timeout does not imply cancellation.

## Testing

Run `python tools/check-cli.py release/v1.0.13` on Windows. It starts an offscreen `--lab` host and only moves generated files. Real Explorer icon placement is disabled in lab mode.
