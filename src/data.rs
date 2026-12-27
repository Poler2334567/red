//! Reads Claude Code's saved sessions. Never writes to them.
use chrono::{DateTime, Local, NaiveDate};
use crate::online::{self, OnlineChats};
use serde_json::Value;
use std::collections::{BTreeMap, HashMap};
use std::fs::{self, File};
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::time::SystemTime;

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Who {
    User,
    Claude,
    Note,
}

#[derive(Clone, PartialEq, Debug)]
pub struct Entry {
    pub who: Who,
    pub text: String,
}

impl Entry {
    pub fn new(who: Who, text: impl Into<String>) -> Self {
        Self { who, text: text.into() }
    }
}

#[derive(Clone, Debug)]
pub struct Session {
    pub id: String,
    pub title: String,
    pub cwd: String,
    pub path: PathBuf,
    pub modified: SystemTime,
    /// Lowercase title, folder and prompts, for search.
    pub search: String,
}

#[derive(Clone, Copy, Default, PartialEq, Debug)]
pub struct Usage {
    pub input: u64,
    pub output: u64,
    pub cache_write: u64,
    pub cache_read: u64,
}

impl Usage {
    pub fn total(&self) -> u64 {
        self.input + self.output + self.cache_write + self.cache_read
    }

    fn add(&mut self, o: Usage) {
        self.input += o.input;
        self.output += o.output;
        self.cache_write += o.cache_write;
        self.cache_read += o.cache_read;
    }
}

#[derive(Default)]
pub struct Library {
    pub sessions: Vec<Session>,
    pub by_day: BTreeMap<NaiveDate, Usage>,
    pub by_project: Vec<(String, Usage)>,
    pub online: OnlineChats,
}

pub fn home() -> PathBuf {
    std::env::home_dir().unwrap_or_else(|| "/".into())
}

pub fn projects_dir() -> PathBuf {
    std::env::var_os("CLAUDE_CONFIG_DIR")
        .map_or_else(|| home().join(".claude"), PathBuf::from)
        .join("projects")
}

/// Shortens the home folder to `~`.
pub fn pretty(path: &str) -> String {
    match Path::new(path).strip_prefix(home()) {
        Ok(rest) if rest.as_os_str().is_empty() => "~".into(),
        Ok(rest) => format!("~/{}", rest.display()),
        Err(_) => path.into(),
    }
}

/// Valid JSON lines only: a session being written can end in half a line.
pub fn records(path: &Path) -> impl Iterator<Item = Value> {
    File::open(path)
        .into_iter()
        .flat_map(|f| BufReader::new(f).split(b'\n').map_while(Result::ok))
        .filter_map(|line| serde_json::from_slice(&line).ok())
}

fn session_files(dir: &Path, out: &mut Vec<PathBuf>) {
    for e in fs::read_dir(dir).into_iter().flatten().flatten() {
        let path = e.path();
        match e.file_type() {
            Ok(t) if t.is_dir() => session_files(&path, out),
            Ok(t) if t.is_file() && path.extension().is_some_and(|x| x == "jsonl") => out.push(path),
            _ => {}
        }
    }
}

// shortcut: re-reads every session on each scan, cache by modified time once scans take seconds
pub fn scan(root: &Path) -> Library {
    let mut files = Vec::new();
    session_files(root, &mut files);
    let mut lib = Library::default();
    // One reply spans several lines that share an id and repeat its usage, so the last one wins.
    let mut replies: HashMap<String, (NaiveDate, String, Usage)> = HashMap::new();

    for path in files {
        let (mut cwd, mut title, mut prompts) = (String::new(), String::new(), Vec::new());
        for r in records(&path) {
            if cwd.is_empty() {
                cwd = r["cwd"].as_str().unwrap_or_default().into();
            }
            match r["type"].as_str() {
                Some("ai-title") => title = r["aiTitle"].as_str().unwrap_or_default().into(),
                Some("user") => prompts.extend(entries(&r).into_iter().map(|e| e.text)),
                Some("assistant") => {
                    let m = &r["message"];
                    let day = r["timestamp"].as_str().and_then(|t| DateTime::parse_from_rfc3339(t).ok());
                    if let (Some(id), Some(day)) = (m["id"].as_str(), day) {
                        let n = |k: &str| m["usage"][k].as_u64().unwrap_or(0);
                        let usage = Usage {
                            input: n("input_tokens"),
                            output: n("output_tokens"),
                            cache_write: n("cache_creation_input_tokens"),
                            cache_read: n("cache_read_input_tokens"),
                        };
                        let day = day.with_timezone(&Local).date_naive();
                        replies.insert(id.into(), (day, cwd.clone(), usage));
                    }
                }
                _ => {}
            }
        }
        // Deeper files belong to subagents: they count as usage but are not chats.
        let is_session = path.parent().and_then(Path::parent) == Some(root);
        let Some(first) = prompts.first().filter(|_| is_session) else { continue };
        if title.is_empty() {
            title = first.split_whitespace().collect::<Vec<_>>().join(" ").chars().take(80).collect();
        }
        lib.sessions.push(Session {
            id: path.file_stem().unwrap_or_default().to_string_lossy().into(),
            search: format!("{title}\n{cwd}\n{}", prompts.join("\n")).to_lowercase(),
            modified: fs::metadata(&path).and_then(|m| m.modified()).unwrap_or(SystemTime::UNIX_EPOCH),
            title,
            cwd,
            path,
        });
    }
    lib.sessions.sort_by_key(|s| std::cmp::Reverse(s.modified));

    let mut projects: HashMap<String, Usage> = HashMap::new();
    for (day, project, usage) in replies.into_values() {
        lib.by_day.entry(day).or_default().add(usage);
        projects.entry(project).or_default().add(usage);
    }
    lib.online = online::load();
    lib.by_project = projects.into_iter().collect();
    lib.by_project.sort_by_key(|(_, u)| std::cmp::Reverse(u.total()));
    lib
}

/// What was said in one saved or streamed message. Steps are not part of it, they belong in Activity.
pub fn entries(r: &Value) -> Vec<Entry> {
    let who = match r["type"].as_str() {
        Some("user") => Who::User,
        Some("assistant") => Who::Claude,
        _ => return vec![],
    };
    if r["isMeta"] == true || r["isSidechain"] == true || r["parent_tool_use_id"].is_string() {
        return vec![];
    }
    let content = &r["message"]["content"];
    if let Some(text) = content.as_str() {
        return shown(who, text).into_iter().collect();
    }
    content
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|b| match b["type"].as_str() {
            Some("text") => shown(who, b["text"].as_str()?),
            _ => None,
        })
        .collect()
}

fn shown(who: Who, text: &str) -> Option<Entry> {
    const HIDDEN: [&str; 5] =
        ["<local-command-", "<command-", "<task-notification>", "<system-reminder>", "Base directory for this skill:"];
    let text = text.trim();
    let hidden = text.is_empty() || who == Who::User && HIDDEN.iter().any(|h| text.starts_with(h));
    (!hidden).then(|| Entry::new(who, text))
}

/// One short line saying what a tool call is about.
pub fn tool_detail(input: &Value) -> String {
    let detail = ["description", "command", "file_path", "pattern", "query", "url"]
        .iter()
        .find_map(|k| input[k].as_str())
        .unwrap_or_default();
    detail.lines().next().unwrap_or_default().chars().take(140).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn scan_reads_sessions_and_counts_each_reply_once() {
        let root = std::env::temp_dir().join(format!("red-test-{}", std::process::id()));
        let sub = root.join("proj/abc/subagents");
        fs::create_dir_all(&sub).unwrap();
        let reply = |id: &str, out: u64| {
            json!({"type":"assistant","cwd":"/w","timestamp":"2026-12-26T23:34:45.621Z","message":{"id":id,
                "content":[{"type":"tool_use","name":"Bash","input":{"command":"ls"}}],
                "usage":{"input_tokens":1,"output_tokens":out,"cache_read_input_tokens":10}}})
        };
        let user = |t: &str| json!({"type":"user","cwd":"/w","message":{"content":t}});
        let main = [user("<command-name>/mcp"), user("Fix the Boat"), reply("m1", 5), reply("m1", 7)];
        let text = main.iter().map(|v| v.to_string() + "\n").collect::<String>() + "{\"half";
        fs::write(root.join("proj/abc.jsonl"), text).unwrap();
        fs::write(sub.join("agent.jsonl"), format!("{}\n{}", user("side job"), reply("m2", 1))).unwrap();
        fs::write(root.join("proj/empty.jsonl"), user("<command-name>/x").to_string()).unwrap();

        let lib = scan(&root);
        let chat: Vec<_> = records(&root.join("proj/abc.jsonl")).flat_map(|r| entries(&r)).collect();
        fs::remove_dir_all(&root).unwrap();

        assert_eq!(lib.sessions.len(), 1);
        assert_eq!((lib.sessions[0].id.as_str(), lib.sessions[0].title.as_str()), ("abc", "Fix the Boat"));
        assert!(lib.sessions[0].search.contains("boat"));
        let want = Usage { input: 2, output: 8, cache_write: 0, cache_read: 20 };
        assert_eq!(lib.by_project, vec![("/w".into(), want)]);
        assert_eq!(lib.by_day.values().copied().collect::<Vec<_>>(), vec![want]);
        assert_eq!(chat, [Entry::new(Who::User, "Fix the Boat")]);
    }
}
