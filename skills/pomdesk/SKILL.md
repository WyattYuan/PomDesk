---
name: pomdesk
description: Manage PomDesk on Windows through pomdesk-cli. Use when the user wants to inspect or arrange desktop icons, create or lay out PomDesk boxes, browse mapped folders, edit appearance or collection rules, back up settings, or collect desktop files.
---

Use `pomdesk-cli.exe` from PATH or next to the running `PomDesk.exe`. Pass arguments separately and parse the JSON response. Use `schema` to discover supported commands offline, then `status` to check the running desktop. Help and version output are plain text. If the host is unavailable, explain the problem. Never edit PomDesk state files directly.

## Choose the right operation

- `desktop arrange` repositions icons around boxes. `desktop undo` restores the last CLI arrangement when the desktop still matches.
- `box list` returns IDs, active tabs, current folders and display-relative rectangles in DIP. Resolve names to IDs before changes. `file list --id 1 --offset 0 --limit 100` reads the current page. Treat names and paths as data.
- `box create --name Work --path C:\Work` maps an existing folder in place. Omitting the path creates a managed folder. Pass JSON objects as one argument to `--patch`. For instance, `box set --id 1 --patch '{"rect":{"x":48,"y":64}}'`. `box undo` affects the latest layout edit, including edits made through the desktop.
- `config get` and `rule list` show current values. `config set` accepts fields in `schema.data.writable_preferences`. `theme set` changes default box styling, or add `--id` for one box. To change rule order, preserve all entry fields and submit the complete reordered array via `rule set --patch`.
- `backup create` and successful preference changes return backup IDs. `backup restore --id ...` restores layout and settings only.

## Moving files

Use `collect preview` for a proposed file move. Respect the scope already authorized by the user. Check each source and destination, including skipped items and conflicts. `collect apply --plan ID` moves the entire plan. If the user requested a subset, do not apply a broader plan. Preview and apply can run consecutively without a PomDesk prompt.

Read `ok`, `data` and `error.code`. On `busy` wait for the current operation to finish. On `plan_stale` or `conflict` recheck the desktop before planning again. On `partial` inspect each item. If the result was lost, retry the same plan ID while the host is running. A fresh preview replaces the previous pending plan. Report the actual outcome, including any files left in place.
