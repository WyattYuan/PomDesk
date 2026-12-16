use super::*;
use crate::{
    agent_api::{fail, ok, schema, Request},
    agent_pipe::Call,
    history, surface,
};
use serde_json::{json, Value};
use std::sync::mpsc::Sender;

#[derive(Default)]
pub(super) struct State {
    pub incoming: Option<Receiver<Call>>,
    positions: Option<surface::UndoPositions>,
}

type Output = std::result::Result<Value, String>;
fn patch<T: serde::Serialize + serde::de::DeserializeOwned>(
    target: &T,
    changes: &Value,
) -> std::result::Result<T, String> {
    let mut v = serde_json::to_value(target).map_err(|e| e.to_string())?;
    for (key, value) in changes.as_object().ok_or("Expected JSON object")? {
        *v.get_mut(key)
            .ok_or_else(|| format!("Unknown field: {key}"))? = value.clone();
    }
    let next: T = serde_json::from_value(v.clone()).map_err(|e| e.to_string())?;
    if json!(next) != v {
        return Err("Incomplete or unknown nested fields".into());
    }
    Ok(next)
}
fn invalid(e: impl ToString) -> Value {
    fail("invalid_input", e)
}
fn io<T>(r: std::io::Result<T>) -> std::result::Result<T, String> {
    r.map_err(|e| e.to_string())
}

impl Desk {
    pub(super) unsafe fn agent_dispatch(&mut self) {
        while let Some(call) = self.agent.incoming.as_ref().and_then(|r| r.try_recv().ok()) {
            let response = if Instant::now() >= call.deadline {
                fail("timeout", "Request expired before dispatch")
            } else {
                match serde_json::from_value::<Request>(call.request) {
                    Err(e) => invalid(e),
                    Ok(req) => match req.validate() {
                        Err(e) => invalid(e),
                        Ok(()) => match self.agent_command(req, call.reply.clone()) {
                            Ok(Value::Null) => continue, // Transfer worker owns the response.
                            Ok(reply) => reply,
                            Err(e) => fail("operation_failed", e),
                        },
                    },
                }
            };
            let _ = call.reply.send(response);
        }
    }

    unsafe fn agent_command(&mut self, req: Request, reply: Sender<Value>) -> Output {
        let cmd = req.command.as_str();
        let opts = &req.options;
        let id = opts.get("id").and_then(|s| s.parse::<u64>().ok());
        let patch_value = opts
            .get("patch")
            .map(|s| serde_json::from_str::<Value>(s).expect("validated JSON"));
        let changes = patch_value.as_ref().unwrap_or(&Value::Null);
        let backups = || history::list(&self.dir, &self.layout, &self.settings);
        match cmd {
            "schema" => return Ok(ok(schema())),
            "status" => {
                return Ok(ok(
                    json!({"version":env!("CARGO_PKG_VERSION"),"pid":std::process::id(),"lab":self.lab,
              "boxes":self.layout.groups.len(),"busy":self.files.busy(),"editing":self.editor.is_some(),
              "displays":self.screens.iter().map(|s|json!({"id":s.name,"dpi":s.dpi,"width":dip(s.area.w,s.dpi),"height":dip(s.area.h,s.dpi)})).collect::<Vec<_>>()}),
                ))
            }
            "box list" => {
                return Ok(ok(json!(self
                    .layout
                    .groups
                    .iter()
                    .map(|g| self.agent_group(g))
                    .collect::<Vec<_>>())))
            }
            "file list" => {
                let id = id.unwrap();
                let Some(g) = self.layout.group(id) else {
                    return Ok(fail("not_found", "Unknown box"));
                };
                let root = g
                    .current()
                    .root()
                    .map(|r| self.navigation.current(g, g.active, r));
                if let Some(root) = root {
                    match self.catalog.available(root) {
                        Some(true) => {}
                        Some(false) => return Ok(fail("unavailable", "Folder unavailable")),
                        None => {
                            self.catalog.scan(root.to_owned());
                            return Ok(fail("busy", "Folder is loading"));
                        }
                    }
                }
                let Some(page) = self.pages.get(&id) else {
                    return Ok(fail("busy", "Box is not ready"));
                };
                let offset = opts.get("offset").map_or(0, |s| s.parse().unwrap());
                let limit = opts.get("limit").map_or(100, |s| s.parse().unwrap());
                let paths = page.paths();
                let items = paths.iter().skip(offset).take(limit).collect::<Vec<_>>();
                return Ok(ok(
                    json!({"id":id,"directory":root,"offset":offset,"total":paths.len(),"items":items}),
                ));
            }
            "backup list" => return Ok(ok(json!(io(backups())?))),
            "rule list" => return Ok(ok(json!(self.settings.rules))),
            "config get" => return Ok(ok(json!(self.settings.editable()))),
            _ => {}
        }
        if cmd == "collect apply" {
            if let Some(result) = self.collection_result(&opts["plan"]) {
                return Ok(result);
            }
        }
        if self.files.busy()
            || self.drag.is_some()
            || self.editor.is_some()
            || self.panels.values().any(|p| p.files().manipulating())
        {
            return Ok(fail(
                "busy",
                "Finish the current file operation or settings edit first",
            ));
        }
        match cmd {
            "collect preview" => {
                self.agent_preview(reply)?;
                Ok(Value::Null)
            }
            "collect apply" => self.agent_apply(&opts["plan"], reply),
            "desktop arrange" | "desktop undo" => {
                if self.lab || self.quiet.is_some() {
                    return Ok(fail(
                        "unavailable",
                        "Real desktop positions are unavailable in this mode",
                    ));
                }
                let msg = if cmd == "desktop arrange" {
                    let occupied = self.panels.values().map(|p| p.rect).collect::<Vec<_>>();
                    let (msg, undo) = surface::arrange_reversible(&occupied, &self.screens)?;
                    if undo.is_some() {
                        self.agent.positions = undo
                    }
                    msg
                } else {
                    let previous = self
                        .agent
                        .positions
                        .as_ref()
                        .ok_or("No desktop arrangement to undo")?;
                    let msg = previous.restore(&self.screens)?;
                    self.agent.positions = None;
                    msg
                };
                Ok(ok(json!({"message":msg})))
            }
            "backup create" => Ok(ok(
                json!({"id":io(history::agent_backup(&self.dir,&self.layout,&self.settings,true))?}),
            )),
            "backup restore" => {
                let (layout, settings) = io(history::restore(
                    &self.dir,
                    &self.layout,
                    &self.settings,
                    &opts["id"],
                    self.default_storage().as_deref(),
                ))?;
                self.apply_settings(layout, settings, true)?;
                self.request_render();
                Ok(ok(json!({"restored":opts["id"]})))
            }
            "box undo" => {
                if self.undo.is_empty() {
                    return Ok(fail("not_found", "No box layout to undo"));
                }
                self.action(0, Hit::Blank, self.screens[0].area.center(), Action::Undo)
                    .map_err(|e| e.to_string())?;
                io(self.writer.commit(&self.layout, &self.settings))?;
                Ok(ok(json!({"undone":true})))
            }
            "box create" | "box set" => self.agent_box(&req, changes, id),
            "config set" | "rule set" | "theme set" => {
                let mut next = self.settings.clone();
                let edit: std::result::Result<(), String> = (|| {
                    match cmd {
                        "rule set" => next.rules = patch(&next.rules, changes)?,
                        "theme set" => {
                            if let Some(id) = id {
                                if self.layout.group(id).is_none() {
                                    return Err("Unknown box".into());
                                }
                                let value = next.boxes.entry(id).or_default();
                                *value = patch(value, changes)?;
                            } else {
                                next.defaults = patch(&next.defaults, changes)?
                            }
                            let values = json!(next.style(id.unwrap_or(0)));
                            for (key, value) in changes.as_object().unwrap() {
                                if !value.is_null() && values[key] != *value {
                                    return Err(format!("Out of range: {key}"));
                                }
                            }
                        }
                        _ => {
                            for key in changes.as_object().unwrap().keys() {
                                if !crate::agent_api::PREFERENCES.contains(&key.as_str()) {
                                    return Err(format!("Not a writable preference: {key}"));
                                }
                            }
                            next = patch(&next, changes)?;
                        }
                    }
                    next.validate().map_err(str::to_owned)
                })();
                if let Err(e) = edit {
                    return Ok(invalid(e));
                }
                if next == self.settings {
                    return Ok(ok(json!({"changed":false})));
                }
                let backup = io(history::agent_backup(
                    &self.dir,
                    &self.layout,
                    &self.settings,
                    false,
                ))?;
                self.apply_settings(self.layout.clone(), next, false)?;
                self.request_render();
                Ok(ok(json!({"changed":true,"backup_id":backup})))
            }
            _ => Ok(invalid("Unknown command")),
        }
    }

    fn agent_group(&self, g: &Group) -> Value {
        let tabs=g.tabs.iter().enumerate().map(|(index,t)|{
            let kind=match t.content{Content::Links(_)=>"links",Content::Managed(_)=>"managed",Content::Folder(_)=>"mapped",Content::Notes(_)=>"notes",Content::Recent=>"recent"};
            json!({"index":index,"title":t.title,"type":kind,"root":t.root(),"current":t.root().map(|r|self.navigation.current(g,index,r))})
        }).collect::<Vec<_>>();
        json!({"id":g.id,"active":g.active,"tabs":tabs,"rect":g.rect,"folded":g.folded,"style":self.settings.style(g.id)})
    }

    unsafe fn agent_box(&mut self, req: &Request, changes: &Value, id: Option<u64>) -> Output {
        let old = self.layout.clone();
        let mut next = old.clone();
        let mut settings = self.settings.clone();
        let mut made = None;
        let id = if let Some(id) = id {
            let Some(group) = next.group_mut(id) else {
                return Ok(fail("not_found", "Unknown box"));
            };
            let mut change = changes.clone();
            if let Some(rect) = change.as_object_mut().unwrap().remove("rect") {
                group.rect = match patch(&group.rect, &rect) {
                    Ok(p) => p,
                    Err(e) => return Ok(invalid(e)),
                };
                if !self.screens.iter().any(|s| s.name == group.rect.display) {
                    return Ok(invalid("Unknown display"));
                }
            }
            if let Some(n) = change.as_object_mut().unwrap().remove("active") {
                let Some(n) = n.as_u64().filter(|&n| n < group.tabs.len() as u64) else {
                    return Ok(invalid("Unknown tab"));
                };
                group.active = n as usize;
            }
            if let Some(v) = change.as_object_mut().unwrap().remove("folded") {
                let Some(b) = v.as_bool() else {
                    return Ok(invalid("Expected boolean folded"));
                };
                group.folded = b;
            }
            if let Some(v) = change.as_object_mut().unwrap().remove("title") {
                let Some(title) = v.as_str() else {
                    return Ok(invalid("Expected title string"));
                };
                let tab = &mut group.tabs[group.active];
                if matches!(tab.content, Content::Managed(_) | Content::Links(_)) {
                    for rule in &mut settings.rules.entries {
                        if rule.target == tab.title {
                            rule.target = title.trim().into()
                        }
                    }
                }
                tab.title = title.trim().into();
            }
            if !change.as_object().unwrap().is_empty() {
                return Ok(invalid("Unexpected box field"));
            }
            if let Err(e) = next.validate().and_then(|_| settings.validate()) {
                return Ok(invalid(e));
            }
            id
        } else {
            let title = req.options["name"].trim();
            let screen = &self.screens[0];
            let p = screen.area.center();
            let place = screen.place(R::new(
                p.x - scale(192, screen.dpi),
                p.y - scale(122, screen.dpi),
                scale(384, screen.dpi),
                scale(244, screen.dpi),
            ));
            let id = next.add_group(place, config::links(title));
            if id == 0 {
                return Ok(invalid("Invalid name or box limit reached"));
            }
            let tab = if let Some(path) = req.options.get("path") {
                let p = PathBuf::from(path);
                if !p.is_absolute() || !self.permitted(&p) || !p.is_dir() {
                    return Ok(invalid("Expected an accessible absolute folder"));
                }
                if self
                    .layout
                    .groups
                    .iter()
                    .flat_map(|g| &g.tabs)
                    .filter_map(Tab::root)
                    .any(|root| lexical_path_key(root) == lexical_path_key(&p))
                {
                    return Ok(fail("conflict", "Folder is already mapped"));
                }
                Tab::new(title.to_owned(), Content::Folder(p))
            } else {
                let tab = self.managed_tab(title)?;
                made = tab.root().map(Path::to_owned);
                tab
            };
            next.group_mut(id).unwrap().tabs[0] = tab;
            id
        };
        if let Err(e) = next
            .validate()
            .map_err(std::io::Error::other)
            .and_then(|_| self.writer.commit(&next, &settings))
        {
            if let Some(path) = made {
                let _ = std::fs::remove_dir(path);
            }
            return Err(e.to_string());
        }
        let previous_rules = (settings.rules != self.settings.rules)
            .then(|| (self.settings.rules.clone(), settings.rules.clone()));
        self.layout = next;
        self.settings = settings;
        self.changed(old).map_err(|e| e.to_string())?;
        if let (Some(previous), Some(rules)) = (self.undo.last_mut(), previous_rules) {
            previous.rules = Some(rules);
        }
        Ok(ok(self.agent_group(self.layout.group(id).unwrap())))
    }
}
