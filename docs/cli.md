# PomDesk CLI

Run `pomdesk-cli.exe` beside the Windows desktop host. The client uses a local named pipe scoped to the current user and Windows session. It accepts no network connections. `schema`, `--help` and `--version` work offline. The [PomDesk Agent Skill](../skills/pomdesk/SKILL.md) is optional.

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

Run `python tools/check-cli.py release/v1.0.10` on Windows. It starts an offscreen `--lab` host and only moves generated files. Real Explorer icon placement is disabled in lab mode.
