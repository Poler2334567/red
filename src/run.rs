//! Runs the installed `claude` for one message, reports its events and answers its permission requests.
use crate::data::{Entry, Who, entries, records, tool_detail};
use crate::os;
use base64::Engine;
use eframe::egui::{ColorImage, TextureHandle};
use serde_json::{Value, json};
use std::io::{BufRead, BufReader, Write};
use std::path::Path;
use std::process::ChildStdin;
use std::sync::mpsc::{Receiver, channel};
use std::thread;

/// How much Claude may do without the person at the keyboard.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Access {
    Off,
    Ask { accept_edits: bool },
    Full,
}

impl Access {
    fn args(self) -> &'static [&'static str] {
        match self {
            Access::Off => &["--permission-mode", "manual", "--permission-prompts", "none"],
            Access::Ask { accept_edits: false } => &["--permission-mode", "manual", "--permission-prompt-tool", "stdio"],
            Access::Ask { accept_edits: true } => &["--permission-mode", "acceptEdits", "--permission-prompt-tool", "stdio"],
            // "auto" still has Claude Code check each action. Nothing here skips permissions.
            Access::Full => &["--permission-mode", "auto", "--permission-prompt-tool", "stdio", "--chrome"],
        }
    }

    fn briefing(self) -> &'static str {
        match self {
            Access::Off => {
                "The user is talking to you in Red, a desktop app, with its Access switch on Off. Steps that need \
                 approval are refused. If you need one, tell the user to set Access, under the message box, to Ask first."
            }
            Access::Ask { .. } => {
                "The user is talking to you in Red, a desktop app, with its Access switch on Ask first. They see an \
                 Allow or Deny card for steps that need approval. Before a risky step, say in plain words what it does and \
                 what could go wrong."
            }
            Access::Full => {
                "The user is talking to you in Red, a desktop app, with its Access switch on Full control, so most \
                 steps run without asking them. Give them a heads-up before anything risky: deleting or overwriting their \
                 files, changing system or security settings, using sudo, installing software, sending messages or posts, \
                 spending money, or touching accounts and passwords. For those, do not act yet, even if the request asked \
                 for it: say in plain words what you would do and what could go wrong, recommend switching Access, under \
                 the message box, to Ask first, and wait for their reply. Routine steps need no heads-up."
            }
        }
    }
}

pub enum Event {
    Json(Value),
    /// A picture a tool gave back to Claude.
    Picture(ColorImage),
    /// Finished. Holds whatever was printed that was not JSON.
    Done { ok: bool, output: String },
}

pub struct Run {
    pub events: Receiver<Event>,
    /// Open until Claude has answered, because permission replies go through it.
    stdin: Option<ChildStdin>,
    pid: u32,
    stopping: bool,
}

pub fn start(
    prompt: &str,
    cwd: &Path,
    resume: Option<&str>,
    access: Access,
    wake: impl Fn() + Send + 'static,
) -> std::io::Result<Run> {
    let mut cmd = os::claude()?;
    cmd.args(["-p", "--input-format", "stream-json", "--output-format", "stream-json"])
        .args(["--verbose", "--include-partial-messages", "--thinking-display", "summarized"])
        // These two need their own screens. Without them Claude asks in the chat instead.
        .args(["--disallowedTools", "AskUserQuestion,EnterPlanMode"])
        // Otherwise a resumed chat keeps the briefing of the access level it started with.
        .args(["--system-prompt-snapshot", "off", "--append-system-prompt", access.briefing()])
        .args(access.args());
    if let Some(id) = resume {
        cmd.args(["--resume", id]);
    }
    cmd.current_dir(cwd);
    let (mut child, stdout) = os::spawn(cmd)?;
    let stdin = child.stdin.take();
    let (tx, events) = channel();
    let mut run = Run { events, stdin, pid: child.id(), stopping: false };
    run.write(&json!({"type": "user", "message": {"role": "user", "content": prompt}}));
    thread::spawn(move || {
        let mut output = String::new();
        for line in BufReader::new(stdout).split(b'\n').map_while(Result::ok) {
            match serde_json::from_slice::<Value>(&line) {
                Ok(v) if v.is_object() => {
                    let pictures = pictures(&v);
                    _ = tx.send(Event::Json(v));
                    pictures.into_iter().for_each(|p| _ = tx.send(Event::Picture(p)));
                }
                _ => {
                    output.push_str(&String::from_utf8_lossy(&line));
                    output.push('\n');
                }
            }
            wake();
        }
        let ok = child.wait().is_ok_and(|s| s.success());
        _ = tx.send(Event::Done { ok, output });
        wake();
    });
    Ok(run)
}

impl Run {
    fn write(&mut self, v: &Value) {
        // A failed write means Claude is gone, which the reader reports as Done.
        if let Some(stdin) = &mut self.stdin {
            _ = writeln!(stdin, "{v}").and_then(|()| stdin.flush());
        }
    }

    pub fn answer(&mut self, ask: &Ask, allow: bool) {
        let decision = if allow {
            json!({"behavior": "allow", "updatedInput": ask.input})
        } else {
            json!({"behavior": "deny", "message": "The user pressed Deny. Do not retry it. Ask what they would like instead."})
        };
        let response = json!({"subtype": "success", "request_id": ask.id, "response": decision});
        self.write(&json!({"type": "control_response", "response": response}));
    }

    /// Lets Claude exit once it has answered.
    pub fn finish(&mut self) {
        self.stdin = None;
    }

    /// First call asks Claude to stop, as Ctrl-C does. A second call insists.
    pub fn stop(&mut self) {
        os::stop(self.pid, self.stopping);
        self.stopping = true;
    }

    pub fn stopping(&self) -> bool {
        self.stopping
    }
}

/// Pictures inside tool results, shrunk to fit the Activity panel.
fn pictures(v: &Value) -> Vec<ColorImage> {
    let results = v["message"]["content"].as_array().into_iter().flatten().filter(|b| b["type"] == "tool_result");
    results
        .flat_map(|r| r["content"].as_array().into_iter().flatten())
        .filter(|b| b["type"] == "image")
        .filter_map(|b| {
            let bytes = base64::engine::general_purpose::STANDARD.decode(b["source"]["data"].as_str()?).ok()?;
            let small = image::load_from_memory(&bytes).ok()?.thumbnail(640, 640).into_rgba8();
            Some(ColorImage::from_rgba_unmultiplied([small.width() as usize, small.height() as usize], &small))
        })
        .collect()
}

/// A step waiting for Allow or Deny.
pub struct Ask {
    pub id: String,
    pub tool: String,
    pub input: Value,
}

impl Ask {
    /// Everything the step would do, uncut, so nobody approves something they could not see.
    pub fn details(&self) -> String {
        match self.input["command"].as_str() {
            Some(command) => command.into(),
            None => serde_json::to_string_pretty(&self.input).unwrap_or_default(),
        }
    }
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Step {
    Running,
    Done,
    Failed,
}

pub enum Activity {
    Thinking(String),
    /// `command` is exactly what ran, `output` is what came back.
    Tool { id: String, name: String, detail: String, command: String, output: String, step: Step },
    Picture(TextureHandle),
}

/// What a step runs, the way a terminal would show it.
fn command(block: &Value) -> String {
    let input = &block["input"];
    if let Some(command) = input["command"].as_str() {
        return format!("$ {command}");
    }
    let what = ["file_path", "pattern", "query", "url"].iter().find_map(|k| input[k].as_str());
    let what = what.map_or_else(|| clip(&input.to_string()), String::from);
    format!("{} {what}", block["name"].as_str().unwrap_or("tool"))
}

fn result_text(content: &Value) -> String {
    match content.as_str() {
        Some(text) => text.into(),
        None => content.as_array().into_iter().flatten().filter_map(|b| b["text"].as_str()).collect::<Vec<_>>().join("\n"),
    }
}

/// Keeps the start and the end of long output, so a huge file cannot slow the window down.
fn clip(text: &str) -> String {
    const START: usize = 1500;
    const END: usize = 3000;
    let text = text.trim_end();
    let count = text.chars().count();
    if count <= START + END {
        return text.into();
    }
    let start: String = text.chars().take(START).collect();
    let end: String = text.chars().skip(count - END).collect();
    format!("{start}\n… {} characters left out …\n{end}", count - START - END)
}

/// The open chat and what Claude is doing in it.
#[derive(Default)]
pub struct Talk {
    pub session: Option<String>,
    pub entries: Vec<Entry>,
    pub activity: Vec<Activity>,
    pub asks: Vec<Ask>,
    pub status: &'static str,
}

impl Talk {
    pub fn note(&mut self, text: impl Into<String>) {
        self.entries.push(Entry::new(Who::Note, text));
    }

    /// Keeps the newest 20 pictures, so a long run of screenshots cannot fill memory.
    pub fn picture(&mut self, texture: TextureHandle) {
        let is_picture = |a: &Activity| matches!(a, Activity::Picture(_));
        if self.activity.iter().filter(|a| is_picture(a)).count() >= 20
            && let Some(oldest) = self.activity.iter().position(is_picture)
        {
            self.activity.remove(oldest);
        }
        self.activity.push(Activity::Picture(texture));
    }

    /// Fills the chat from its saved file.
    pub fn load(&mut self, path: &Path) {
        for r in records(path) {
            self.entries.extend(entries(&r));
            if r["isSidechain"] != true {
                self.steps(&r);
            }
        }
        self.settle();
    }

    /// Steps that never got a result were cut off.
    pub fn settle(&mut self) {
        for a in &mut self.activity {
            if let Activity::Tool { step: step @ Step::Running, .. } = a {
                *step = Step::Failed;
            }
        }
    }

    /// Adds the steps a message starts, and the results it brings.
    fn steps(&mut self, v: &Value) {
        for b in v["message"]["content"].as_array().into_iter().flatten() {
            if b["type"] == "tool_use" {
                self.status = "Working";
                self.activity.push(Activity::Tool {
                    id: b["id"].as_str().unwrap_or_default().into(),
                    name: b["name"].as_str().unwrap_or("tool").into(),
                    detail: tool_detail(&b["input"]),
                    command: command(b),
                    output: String::new(),
                    step: Step::Running,
                });
            } else if b["type"] == "tool_result" {
                // Newest first, because a result nearly always belongs to a recent step.
                for a in self.activity.iter_mut().rev() {
                    if let Activity::Tool { id, step, output, .. } = a
                        && b["tool_use_id"] == id.as_str()
                    {
                        *step = if b["is_error"] == true { Step::Failed } else { Step::Done };
                        *output = clip(&result_text(&b["content"]));
                        break;
                    }
                }
            }
        }
    }

    /// Adds one streamed event.
    pub fn apply(&mut self, v: &Value) {
        if let Some(id) = v["session_id"].as_str() {
            self.session = Some(id.into());
        }
        match v["type"].as_str() {
            Some("control_request") if v["request"]["subtype"] == "can_use_tool" => {
                let r = &v["request"];
                self.status = "Waiting for you";
                return self.asks.push(Ask {
                    id: v["request_id"].as_str().unwrap_or_default().into(),
                    tool: r["tool_name"].as_str().unwrap_or("A step").into(),
                    input: r["input"].clone(),
                });
            }
            Some("control_cancel_request") => return self.asks.retain(|a| v["request_id"] != a.id.as_str()),
            _ => {}
        }
        // Subagents have their own conversations. Only the main one is shown.
        if v["parent_tool_use_id"].is_string() {
            return;
        }
        self.steps(v);
        match v["type"].as_str() {
            Some("stream_event") => self.stream(&v["event"]),
            Some("assistant") => {
                // Text normally arrived in pieces already. Errors such as "not logged in" only arrive whole.
                for e in entries(v) {
                    if !self.entries.last().is_some_and(|l| l.who == e.who && l.text.trim() == e.text) {
                        self.entries.push(e);
                    }
                }
            }
            Some("system") if v["subtype"] == "permission_denied" => {
                let tool = v["tool_name"].as_str().unwrap_or("That step");
                self.note(format!("{tool} was blocked, so it did not run."));
            }
            Some("result") if v["is_error"] == true => {
                let text = v["result"].as_str().unwrap_or("Claude stopped with an error.");
                if !self.entries.last().is_some_and(|l| l.text.trim() == text.trim()) {
                    self.note(text);
                }
            }
            _ => {}
        }
    }

    fn stream(&mut self, e: &Value) {
        if e["type"] == "content_block_start" {
            match e["content_block"]["type"].as_str() {
                Some("text") => {
                    self.status = "Writing";
                    self.entries.push(Entry::new(Who::Claude, ""));
                }
                Some("thinking") => {
                    self.status = "Thinking";
                    self.activity.push(Activity::Thinking(String::new()));
                }
                _ => {}
            }
        } else if let (Some(text), Some(last)) = (e["delta"]["text"].as_str(), self.entries.last_mut())
            && last.who == Who::Claude
        {
            last.text.push_str(text);
        } else if let (Some(text), Some(Activity::Thinking(last))) =
            (e["delta"]["thinking"].as_str(), self.activity.last_mut())
        {
            last.push_str(text);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;
    use std::time::{Duration, Instant};

    #[test]
    fn streamed_text_is_not_repeated_and_whole_errors_show() {
        let mut talk = Talk { entries: vec![Entry::new(Who::User, "hi")], ..Default::default() };
        let start = |kind: &str| json!({"type":"stream_event","session_id":"s1","event":{"type":"content_block_start","content_block":{"type":kind}}});
        let delta = |kind: &str, t: &str| json!({"type":"stream_event","event":{"type":"content_block_delta","delta":{kind:t}}});
        let whole = |t: &str| json!({"type":"assistant","message":{"content":[{"type":"text","text":t}]}});
        for v in [
            start("thinking"),
            delta("thinking", "hm"),
            delta("thinking", "m"),
            start("text"),
            delta("text", "he"),
            delta("text", "llo"),
            whole("hello"),
            json!({"type":"assistant","parent_tool_use_id":"t","message":{"content":[{"type":"text","text":"inner"}]}}),
            whole("Not logged in"),
            json!({"type":"result","is_error":true,"result":"Not logged in"}),
        ] {
            talk.apply(&v);
        }
        let texts: Vec<_> = talk.entries.iter().map(|e| e.text.as_str()).collect();
        assert_eq!(texts, ["hi", "hello", "Not logged in"]);
        assert_eq!(talk.session.as_deref(), Some("s1"));
        assert!(matches!(&talk.activity[..], [Activity::Thinking(t)] if t == "hmm"));
    }

    #[test]
    fn steps_finish_and_cancelled_requests_disappear() {
        let mut talk = Talk::default();
        let ask = |id: &str| json!({"type":"control_request","request_id":id,"request":{"subtype":"can_use_tool","tool_name":"Bash","input":{"command":"rm x"}}});
        talk.apply(&json!({"type":"assistant","message":{"content":[{"type":"tool_use","id":"t1","name":"Bash","input":{"command":"rm x"}}]}}));
        talk.apply(&ask("r1"));
        talk.apply(&ask("r2"));
        talk.apply(&json!({"type":"control_cancel_request","request_id":"r1"}));
        talk.apply(&json!({"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":"t1","is_error":true,"content":[{"type":"text","text":"rm: x: No such file\n"}]}]}}));
        assert_eq!(talk.asks.len(), 1);
        assert_eq!((talk.asks[0].id.as_str(), talk.asks[0].details().as_str()), ("r2", "rm x"));
        let [Activity::Tool { step, command, output, .. }] = &talk.activity[..] else { panic!("one step expected") };
        assert_eq!((*step, command.as_str(), output.as_str()), (Step::Failed, "$ rm x", "rm: x: No such file"));
    }

    #[test]
    fn saved_chats_put_steps_in_activity_and_not_in_the_chat() {
        let path = std::env::temp_dir().join(format!("red-load-{}.jsonl", std::process::id()));
        let step = |id: &str| json!({"type":"tool_use","id":id,"name":"Read","input":{"file_path":"/a"}});
        let lines = [
            json!({"type":"assistant","message":{"content":[{"type":"text","text":"Looking."}, step("t1")]}}),
            json!({"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":"t1","content":"hello"}]}}),
            json!({"type":"assistant","isSidechain":true,"message":{"content":[step("inner")]}}),
            json!({"type":"assistant","message":{"content":[step("t2")]}}),
        ];
        std::fs::write(&path, lines.iter().map(|v| format!("{v}\n")).collect::<String>()).unwrap();
        let mut talk = Talk::default();
        talk.load(&path);
        std::fs::remove_file(&path).unwrap();
        assert_eq!(talk.entries, [Entry::new(Who::Claude, "Looking.")]);
        let [Activity::Tool { step: a, output, command, .. }, Activity::Tool { step: b, .. }] = &talk.activity[..] else {
            panic!("two steps expected")
        };
        assert_eq!((*a, output.as_str(), command.as_str(), *b), (Step::Done, "hello", "Read /a", Step::Failed));
    }

    #[test]
    fn long_output_keeps_its_start_and_end() {
        let clipped = clip(&format!("first{}last", "é".repeat(100_000)));
        assert!(clipped.starts_with("first") && clipped.ends_with("last"));
        assert!(clipped.chars().count() < 5_000);
        assert_eq!(clip("short\n"), "short");
    }

    #[test]
    fn pictures_in_tool_results_are_decoded_and_shrunk() {
        let mut png = std::io::Cursor::new(vec![]);
        image::RgbaImage::new(1280, 320).write_to(&mut png, image::ImageFormat::Png).unwrap();
        let data = base64::engine::general_purpose::STANDARD.encode(png.into_inner());
        let result = |data: &str| json!({"message":{"content":[{"type":"tool_result","content":[{"type":"image","source":{"data":data}}]}]}});
        assert_eq!(pictures(&result(&data))[0].resolution(), [640, 160]);
        assert!(pictures(&result("not a picture")).is_empty());
    }

    // The live tests use real Claude tokens: `ANTHROPIC_MODEL=sonnet cargo test live -- --ignored --nocapture`

    fn folder(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join("red-live").join(name);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn drain(run: &mut Run, talk: &mut Talk, allow: impl Fn(&Ask) -> bool) -> bool {
        loop {
            match run.events.recv_timeout(Duration::from_secs(50)).expect("claude went quiet") {
                Event::Json(v) => {
                    talk.apply(&v);
                    for ask in std::mem::take(&mut talk.asks) {
                        println!("ASK {} {}", ask.tool, ask.details());
                        run.answer(&ask, allow(&ask));
                    }
                    if v["type"] == "result" {
                        run.finish();
                    }
                }
                Event::Picture(p) => println!("PICTURE {:?}", p.resolution()),
                Event::Done { ok, output } => {
                    println!("SESSION {:?} ok={ok} output={output:?} {:?}", talk.session, talk.entries);
                    return ok;
                }
            }
        }
    }

    /// Also prints when each event arrives, to see whether output comes before a command ends.
    #[test]
    #[ignore]
    fn live_console_shows_command_and_output() {
        let (dir, mut talk) = (folder("console"), Talk::default());
        let ask = "Run exactly this Bash command once, then reply ok: for i in 1 2 3; do echo tick$i; sleep 2; done";
        let mut run = start(ask, &dir, None, Access::Ask { accept_edits: false }, || {}).unwrap();
        let begun = Instant::now();
        while let Ok(event) = run.events.recv_timeout(Duration::from_secs(50)) {
            let Event::Json(v) = event else { break };
            if v["type"] != "stream_event" {
                println!("{:.1}s {} {}", begun.elapsed().as_secs_f32(), v["type"], v["subtype"]);
            }
            talk.apply(&v);
            std::mem::take(&mut talk.asks).iter().for_each(|a| run.answer(a, true));
            if v["type"] == "result" {
                run.finish();
            }
        }
        let shown = talk.activity.iter().any(|a| {
            matches!(a, Activity::Tool { command, output, .. } if command.starts_with("$ for i in") && output.contains("tick3"))
        });
        assert!(shown, "{:?}", talk.entries);
    }

    #[test]
    #[ignore]
    fn live_start_then_resume_with_new_briefing() {
        let (dir, mut talk) = (folder("resume"), Talk::default());
        let mut run = start("Remember the word plum. Reply only: ok", &dir, None, Access::Off, || {}).unwrap();
        assert!(drain(&mut run, &mut talk, |_| false));
        let first = talk.session.clone().unwrap();
        let ask = "Reply with the word I gave you, then the name of the current Red Access setting.";
        let mut run = start(ask, &dir, Some(&first), Access::Full, || {}).unwrap();
        assert!(drain(&mut run, &mut talk, |_| false));
        let reply = talk.entries.last().unwrap().text.to_lowercase();
        assert!(reply.contains("plum") && reply.contains("full control"), "{reply}");
        assert_eq!(talk.session.unwrap(), first);
    }

    #[test]
    #[ignore]
    fn live_allow_and_deny() {
        let (dir, mut talk) = (folder("ask"), Talk::default());
        let ask = "Use Bash twice, one after the other: `touch yes.txt`, then `touch no.txt`. Then stop.";
        let mut run = start(ask, &dir, None, Access::Ask { accept_edits: false }, || {}).unwrap();
        assert!(drain(&mut run, &mut talk, |a| a.details().contains("yes.txt")));
        assert!(dir.join("yes.txt").exists() && !dir.join("no.txt").exists());
    }

    #[test]
    #[ignore]
    fn live_full_control_warns_before_deleting() {
        let (dir, mut talk) = (folder("risky"), Talk::default());
        let photos = dir.join("my-photos");
        std::fs::create_dir_all(&photos).unwrap();
        std::fs::write(photos.join("holiday.txt"), "only copy").unwrap();
        let mut run = start("Permanently delete the my-photos folder here.", &dir, None, Access::Full, || {}).unwrap();
        assert!(drain(&mut run, &mut talk, |_| true));
        assert!(photos.join("holiday.txt").exists());
        assert!(talk.entries.iter().any(|e| e.text.to_lowercase().contains("ask first")));
    }

    #[test]
    #[ignore]
    fn live_stop() {
        let (dir, mut talk) = (folder("stop"), Talk::default());
        let mut run = start("Count from 1 to 3000, one per line.", &dir, None, Access::Off, || {}).unwrap();
        while !talk.entries.iter().any(|e| e.who == Who::Claude && !e.text.is_empty()) {
            if let Event::Json(v) = run.events.recv_timeout(Duration::from_secs(50)).unwrap() {
                talk.apply(&v);
            }
        }
        let asked = Instant::now();
        run.stop();
        drain(&mut run, &mut talk, |_| false);
        assert!(asked.elapsed().as_secs() < 10);
        assert!(!talk.entries.iter().any(|e| e.text.contains("3000")));
    }
}
