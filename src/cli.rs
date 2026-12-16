mod agent_api;
mod agent_pipe;

use agent_api::*;
use serde_json::{json, Value};
use std::{collections::BTreeMap, process::ExitCode};

use clap::{error::ErrorKind, Arg, ArgAction, Command as Cli};

fn command() -> Cli {
    let mut root = Cli::new("pomdesk-cli")
        .version(env!("CARGO_PKG_VERSION"))
        .about("Control the current user's PomDesk desktop. Commands return JSON.")
        .subcommand_required(true)
        .arg(
            Arg::new("json")
                .long("json")
                .global(true)
                .action(ArgAction::SetTrue)
                .help("Emit structured JSON (default for commands)"),
        )
        .arg(
            Arg::new("lab")
                .long("lab")
                .global(true)
                .help("Use a running isolated test instance"),
        );
    let mut groups = BTreeMap::new();
    for spec in COMMANDS {
        let (group, action) = spec.name.split_once(' ').unwrap_or(("", spec.name));
        let mut cmd = Cli::new(action);
        for &key in spec.required.iter().chain(spec.optional) {
            let help = match key {
                "id" if group == "backup" => "Backup ID returned by backup list",
                "id" => "Box ID returned by box list",
                "name" => "Title of the new box",
                "path" => "Absolute folder to map (omit for managed storage)",
                "patch" if group == "box" => "JSON object with title, rect, folded or active",
                "patch" if group == "theme" => "JSON style fields from config get defaults",
                "patch" => "JSON object of fields to update",
                "plan" => "Plan ID returned by collect preview",
                "offset" => "First item (zero-based)",
                "limit" => "Page size (1..1000, default 100)",
                _ => unreachable!(),
            };
            cmd = cmd.arg(
                Arg::new(key)
                    .long(key)
                    .required(spec.required.contains(&key))
                    .help(help),
            );
        }
        if group.is_empty() {
            root = root.subcommand(cmd)
        } else {
            groups.entry(group).or_insert_with(Vec::new).push(cmd)
        }
    }
    for (name, actions) in groups {
        root = root.subcommand(
            Cli::new(name)
                .subcommand_required(true)
                .subcommands(actions),
        )
    }
    root
}

fn parse(args: impl IntoIterator<Item = String>) -> Result<(Request, Option<String>), clap::Error> {
    let matches =
        command().try_get_matches_from(std::iter::once("pomdesk-cli".to_owned()).chain(args))?;
    let lab = matches.get_one::<String>("lab").cloned();
    let (name, m) = matches.subcommand().unwrap();
    let (command, leaf) = if let Some((action, leaf)) = m.subcommand() {
        (format!("{name} {action}"), leaf)
    } else {
        (name.to_owned(), m)
    };
    let invalid = |e: String| clap::Error::raw(ErrorKind::InvalidValue, e);
    if lab.as_ref().is_some_and(|s| {
        s.is_empty()
            || s.len() > 40
            || !s
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
    }) {
        return Err(invalid("Invalid lab name".into()));
    }
    let options = leaf
        .ids()
        .filter(|id| !matches!(id.as_str(), "json" | "lab"))
        .map(|id| {
            (
                id.to_string(),
                leaf.get_one::<String>(id.as_str()).unwrap().clone(),
            )
        })
        .collect();
    let req = Request {
        schema_version: VERSION,
        command,
        options,
    };
    req.validate().map_err(invalid)?;
    Ok((req, lab))
}

fn run() -> Value {
    let (req, lab) = match parse(std::env::args().skip(1)) {
        Ok(v) => v,
        Err(e) if matches!(e.kind(), ErrorKind::DisplayHelp | ErrorKind::DisplayVersion) => {
            e.exit()
        }
        Err(e) => return fail("invalid_input", e),
    };
    if req.command == "schema" {
        return ok(schema());
    }
    match agent_pipe::request(lab.as_deref(), json!(req)) {
        Ok(data) if data["schema_version"] == VERSION && data["ok"].is_boolean() => data,
        Ok(_) => fail("invalid_reply", "Unexpected PomDesk response"),
        Err(e) => fail(
            match e.kind() {
                std::io::ErrorKind::TimedOut => "timeout",
                std::io::ErrorKind::PermissionDenied => "access_denied",
                _ => "host_unavailable",
            },
            e,
        ),
    }
}
fn main() -> ExitCode {
    let reply = run();
    let code = match reply["error"]["code"].as_str() {
        _ if reply["ok"] == true => 0,
        Some("invalid_input") => 2,
        Some("conflict" | "plan_stale" | "busy") => 3,
        Some("partial") => 4,
        _ => 1,
    };
    if serde_json::to_writer(std::io::stdout().lock(), &reply).is_err() {
        return ExitCode::FAILURE;
    }
    println!();
    ExitCode::from(code)
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn definitions_are_consistent() {
        command().debug_assert();
        for args in [vec!["--help"], vec!["collect", "apply", "--help"]] {
            assert_eq!(
                parse(args.into_iter().map(str::to_string))
                    .unwrap_err()
                    .kind(),
                ErrorKind::DisplayHelp
            );
        }
        assert!(parse(["--json", "collect", "apply", "--plan", "abc"].map(str::to_string)).is_ok());
    }
    #[test]
    fn rejects_ambiguous_or_unbounded_input() {
        for s in [
            "box create --name --json",
            "file list --id 1 --limit 0",
            "box set --id 1 --patch []",
            "collect apply --plan a --plan b",
            "--lab ../abc status",
            "config set --patch {}",
            "box list --yes",
        ] {
            assert!(
                parse(s.split_whitespace().map(str::to_owned)).is_err(),
                "{s}"
            );
        }
        let (r, lab) = parse(
            [
                "--lab",
                "Demo",
                "box",
                "create",
                "--json",
                "--name",
                "学习 计划",
            ]
            .map(str::to_owned),
        )
        .unwrap();
        assert_eq!(r.options["name"], "学习 计划");
        assert_eq!(lab.as_deref(), Some("Demo"));
    }
}
