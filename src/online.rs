//! Normal Claude chats, from the Red Sync browser extension or the data export that claude.ai emails you.
//! Only names and ids are kept. The messages stay in the export.
use crate::os;
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::time::SystemTime;
use std::{fs, io};

#[derive(Default, Clone, PartialEq, Debug)]
pub struct OnlineChat {
    pub name: String,
    pub project: Option<String>,
}

#[derive(Default, Clone, PartialEq, Debug)]
pub struct OnlineChats {
    /// Names by id.
    pub projects: BTreeMap<String, String>,
    pub chats: BTreeMap<String, OnlineChat>,
}

fn saved() -> PathBuf {
    os::data_dir().join("claude-chats.json")
}

pub fn load() -> OnlineChats {
    fs::read(saved()).ok().and_then(|b| serde_json::from_slice(&b).ok()).map(|v| from_saved(&v)).unwrap_or_default()
}

/// Adds an export, as the .zip or one of its .json files, to what was imported before.
pub fn import(path: &Path) -> Result<String, String> {
    let bytes = if path.extension().is_some_and(|e| e.eq_ignore_ascii_case("zip")) {
        unzip(path)
    } else {
        fs::read(path)
    }
    .map_err(|e| format!("Could not read {}: {e}", path.display()))?;
    let mut all = load();
    let (chats, projects) = add_export(&mut all, &bytes);
    if chats + projects == 0 {
        return Err("No Claude chats found in that file. Drop the .zip that claude.ai emailed you.".into());
    }
    save(&all).map_err(|e| format!("Could not save the chat list: {e}"))?;
    Ok(format!("Added {chats} chats and {projects} projects."))
}

pub fn last_change() -> Option<SystemTime> {
    fs::metadata(saved()).and_then(|m| m.modified()).ok()
}

/// Answers one message from Red Sync. Chrome starts Red for this without a window and talks over stdin and stdout.
/// It only does so for the extension named in the file that connect_red_sync writes.
pub fn serve() -> io::Result<()> {
    let result = read_message(&mut io::stdin().lock()).map_err(|e| e.to_string()).and_then(|v| {
        let all = from_sync(&v).ok_or("the chat list was empty, so nothing was changed")?;
        save(&all).map_err(|e| format!("could not save the chat list: {e}"))?;
        Ok(format!("{} chats and {} projects are up to date", all.chats.len(), all.projects.len()))
    });
    let (ok, text) = result.map_or_else(|why| (false, why), |done| (true, done));
    write_message(&mut io::stdout().lock(), &json!({"ok": ok, "text": text}))
}

/// Chrome puts the length first, as four bytes in the machine's own order.
fn read_message(from: &mut impl Read) -> io::Result<Value> {
    let mut size = [0; 4];
    from.read_exact(&mut size)?;
    let size = u32::from_ne_bytes(size);
    if size > 64 << 20 {
        return Err(io::Error::other("the message is too big"));
    }
    let mut bytes = vec![0; size as usize];
    from.read_exact(&mut bytes)?;
    Ok(serde_json::from_slice(&bytes)?)
}

fn write_message(to: &mut impl Write, v: &Value) -> io::Result<()> {
    let bytes = v.to_string().into_bytes();
    to.write_all(&(bytes.len() as u32).to_ne_bytes())?;
    to.write_all(&bytes)?;
    to.flush()
}

/// A sync holds everything, so it replaces the old list and deleted chats disappear.
fn from_sync(v: &Value) -> Option<OnlineChats> {
    let list = |key: &str| {
        let items = v[key].as_array().into_iter().flatten();
        items.filter_map(|i| Some((i["uuid"].as_str()?.to_owned(), i))).collect::<Vec<_>>()
    };
    let chat = |c: &Value| OnlineChat { name: name_of(c), project: c["project"].as_str().map(String::from) };
    let all = OnlineChats {
        projects: list("projects").into_iter().map(|(id, p)| (id, name_of(p))).collect(),
        chats: list("chats").into_iter().map(|(id, c)| (id, chat(c))).collect(),
    };
    (all != OnlineChats::default()).then_some(all)
}

fn name_of(item: &Value) -> String {
    item["name"].as_str().map(str::trim).filter(|n| !n.is_empty()).unwrap_or("Untitled").into()
}

fn unzip(path: &Path) -> io::Result<Vec<u8>> {
    // tar complains when one of the names is missing, which is fine: not every export has projects.
    let out = os::tar().arg("-xOf").arg(path).args(["*conversations*.json", "*projects*.json"]).output()?;
    Ok(out.stdout)
}

fn save(all: &OnlineChats) -> io::Result<()> {
    let path = saved();
    fs::create_dir_all(path.parent().expect("the path has a folder"))?;
    let chats: BTreeMap<_, _> = all.chats.iter().map(|(id, c)| (id, json!({"name": c.name, "project": c.project}))).collect();
    // Write then rename, so a crash cannot leave half a file.
    let draft = path.with_extension("new");
    fs::write(&draft, json!({"projects": all.projects, "chats": chats}).to_string())?;
    fs::rename(draft, path)
}

fn from_saved(v: &Value) -> OnlineChats {
    let text = |v: &Value| v.as_str().map(String::from);
    let projects = v["projects"].as_object().into_iter().flatten();
    let chats = v["chats"].as_object().into_iter().flatten();
    OnlineChats {
        projects: projects.filter_map(|(id, name)| Some((id.clone(), text(name)?))).collect(),
        chats: chats
            .filter_map(|(id, c)| Some((id.clone(), OnlineChat { name: text(&c["name"])?, project: text(&c["project"]) })))
            .collect(),
    }
}

/// Reads one or more JSON lists written back to back. Returns how many chats and projects it held.
// shortcut: holds the whole export in memory, stream it if exports reach gigabytes
fn add_export(all: &mut OnlineChats, bytes: &[u8]) -> (usize, usize) {
    let (mut chats, mut projects) = (0, 0);
    for value in serde_json::Deserializer::from_slice(bytes).into_iter::<Value>().map_while(Result::ok) {
        for item in value.as_array().into_iter().flatten() {
            let Some(id) = item["uuid"].as_str() else { continue };
            let name = name_of(item);
            if item["chat_messages"].is_array() {
                let project = item["project_uuid"].as_str().or(item["project"]["uuid"].as_str()).map(String::from);
                all.chats.insert(id.into(), OnlineChat { name, project });
                chats += 1;
            } else if item["docs"].is_array() || item["prompt_template"].is_string() {
                all.projects.insert(id.into(), name);
                projects += 1;
            }
        }
    }
    (chats, projects)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sync_messages_are_read_and_an_empty_one_is_refused() {
        let sent = json!({"projects":[{"uuid":"p","name":"Boat"}],"chats":[{"uuid":"c","name":null,"project":"p"},{"name":"no id"}]});
        let mut wire = vec![];
        write_message(&mut wire, &sent).unwrap();
        let all = from_sync(&read_message(&mut wire.as_slice()).unwrap()).unwrap();
        assert_eq!(all.projects["p"], "Boat");
        assert_eq!(all.chats.len(), 1);
        assert_eq!(all.chats["c"], OnlineChat { name: "Untitled".into(), project: Some("p".into()) });
        assert!(from_sync(&json!({"projects": [], "chats": []})).is_none());
        assert!(read_message(&mut [255u8; 8].as_slice()).is_err());
    }

    #[test]
    fn export_zip_is_read_and_survives_saving() {
        let dir = std::env::temp_dir().join(format!("red-export-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let chats = json!([{"uuid":"c1","name":"Tides","chat_messages":[],"project_uuid":"p1"},{"uuid":"c2","name":"","chat_messages":[]}]);
        fs::write(dir.join("conversations.json"), chats.to_string()).unwrap();
        fs::write(dir.join("projects.json"), json!([{"uuid":"p1","name":"Boat","docs":[]}]).to_string()).unwrap();
        fs::write(dir.join("users.json"), json!([{"uuid":"u1","full_name":"x"}]).to_string()).unwrap();
        let zipped = os::tar().current_dir(&dir).args(["-acf", "e.zip", "conversations.json", "projects.json", "users.json"]).status();
        assert!(zipped.unwrap().success());
        let bytes = unzip(&dir.join("e.zip")).unwrap();
        fs::remove_dir_all(&dir).unwrap();

        let mut all = OnlineChats::default();
        assert_eq!(add_export(&mut all, &bytes), (2, 1));
        assert_eq!(all.chats["c1"], OnlineChat { name: "Tides".into(), project: Some("p1".into()) });
        assert_eq!(all.chats["c2"].name, "Untitled");
        let chats: BTreeMap<_, _> = all.chats.iter().map(|(id, c)| (id, json!({"name": c.name, "project": c.project}))).collect();
        assert_eq!(from_saved(&json!({"projects": all.projects, "chats": chats})), all);
        assert_eq!(add_export(&mut all, b"not json"), (0, 0));
    }
}
