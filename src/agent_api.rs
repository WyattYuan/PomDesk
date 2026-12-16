use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::BTreeMap;

pub const VERSION: u8 = 1;
pub const PREFERENCES: &[&str] = &[
    "snap",
    "double_click_hide",
    "animations",
    "show_hidden",
    "renderer",
    "theme",
    "backup_days",
    "login_startup",
    "hotkey",
    "hotkey_text",
];
#[derive(Serialize)]
pub struct Command {
    pub name: &'static str,
    pub required: &'static [&'static str],
    pub optional: &'static [&'static str],
    effect: &'static str,
}
const fn cmd(
    name: &'static str,
    required: &'static [&'static str],
    optional: &'static [&'static str],
    effect: &'static str,
) -> Command {
    Command {
        name,
        required,
        optional,
        effect,
    }
}
pub const COMMANDS: &[Command] = &[
    cmd("schema", &[], &[], "offline"),
    cmd("status", &[], &[], "read"),
    cmd("box list", &[], &[], "read"),
    cmd("box create", &["name"], &["path"], "layout"),
    cmd("box set", &["id", "patch"], &[], "layout"),
    cmd("box undo", &[], &[], "layout"),
    cmd("desktop arrange", &[], &[], "positions"),
    cmd("desktop undo", &[], &[], "positions"),
    cmd("file list", &["id"], &["offset", "limit"], "read"),
    cmd("config get", &[], &[], "read"),
    cmd("config set", &["patch"], &[], "settings"),
    cmd("theme set", &["patch"], &["id"], "settings"),
    cmd("rule list", &[], &[], "read"),
    cmd("rule set", &["patch"], &[], "settings"),
    cmd("backup create", &[], &[], "backup"),
    cmd("backup list", &[], &[], "read"),
    cmd("backup restore", &["id"], &[], "restore"),
    cmd("collect preview", &[], &[], "read"),
    cmd("collect apply", &["plan"], &[], "move"),
];

pub fn schema() -> Value {
    json!({"version":env!("CARGO_PKG_VERSION"), "commands":COMMANDS,"writable_preferences":PREFERENCES,"plan_ttl_seconds":300,
        "syntax":"pomdesk-cli <command> [--option value] [--json] [--lab name]",
        "options":{"id":"box ID or backup ID","plan":"plan_id from collect preview",
          "name":"box title","path":"absolute folder to map, omit for managed storage",
          "patch":"JSON object; box set accepts title, active (zero-based), folded, rect {display,x,y,w,h} in DIP; config, rule and theme use keys from config get, rule list and defaults",
          "offset":"file index, default 0","limit":"1..1000, default 100"},
        "examples":[r#"box set --id 1 --patch '{"folded":true}'"#,r#"theme set --patch '{"icon_size":48}'"#],
        "exit_codes":{"0":"success","1":"error","2":"invalid_input","3":"conflict_or_stale","4":"partial"}})
}

#[derive(Serialize, Deserialize, Debug)]
#[serde(deny_unknown_fields)]
pub struct Request {
    pub schema_version: u8,
    pub command: String,
    pub options: BTreeMap<String, String>,
}
impl Request {
    pub fn validate(&self) -> Result<(), String> {
        if self.schema_version != VERSION {
            return Err("Unsupported schema version".into());
        }
        let spec = COMMANDS
            .iter()
            .find(|s| s.name == self.command)
            .ok_or("Unknown command. Run pomdesk-cli schema.")?;
        for key in spec.required {
            if !self.options.contains_key(*key) {
                return Err(format!("Missing --{key}"));
            }
        }
        for (k, v) in &self.options {
            if !spec.required.contains(&k.as_str()) && !spec.optional.contains(&k.as_str()) {
                return Err(format!("Unknown option --{k}"));
            }
            if v.trim().is_empty() || v.contains('\0') {
                return Err(format!("Invalid --{k}"));
            }
            match k.as_str() {
                "id" if self.command != "backup restore" => {
                    v.parse::<u64>().map_err(|_| "Invalid --id")?;
                }
                "patch"
                    if !serde_json::from_str::<Value>(v)
                        .is_ok_and(|v| v.as_object().is_some_and(|m| !m.is_empty())) =>
                {
                    return Err("Expected a nonempty JSON object for --patch".into())
                }
                "offset" | "limit" => {
                    let n = v.parse::<usize>().map_err(|_| format!("Invalid --{k}"))?;
                    if k == "limit" && !(1..=1000).contains(&n) {
                        return Err("Expected --limit 1..1000".into());
                    }
                }
                _ => {}
            }
        }
        Ok(())
    }
}

pub fn ok(data: Value) -> Value {
    json!({"schema_version":VERSION,"ok":true,"data":data,"error":null})
}
pub fn fail(code: &str, message: impl ToString) -> Value {
    json!({"schema_version":VERSION,"ok":false,"data":null,"error":{"code":code,"message":message.to_string()}})
}
