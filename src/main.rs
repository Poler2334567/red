// A release build has no console window on Windows.
#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

mod charts;
mod data;
mod glass;
mod online;
mod os;
mod run;
mod web;

use chrono::{DateTime, Days, Local, NaiveDate};
use charts::short;
use data::{Entry, Library, Session, Usage, Who, pretty};
use glass::{EMBER, MUTED, TEXT};
use eframe::egui::{self, Color32, Key, KeyboardShortcut, Modifiers, RichText};
use run::{Access, Activity, Ask, Event, Run, Step, Talk};
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::mpsc::{Receiver, channel};
use std::time::Duration;

fn main() -> eframe::Result {
    if std::env::args().nth(1).is_some_and(|a| a.starts_with("chrome-extension://")) {
        // Chrome sees a failed reply as a lost connection and shows that, so there is nobody else to tell.
        _ = online::serve();
        return Ok(());
    }
    // Only Red Sync needs this, and it says so itself when it cannot reach Red.
    _ = os::connect_red_sync();
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_inner_size([1240.0, 780.0])
            .with_min_inner_size([860.0, 520.0])
            .with_icon(window_icon())
            .with_fullsize_content_view(true)
            .with_titlebar_shown(false)
            .with_title_shown(false),
        ..Default::default()
    };
    eframe::run_native("Red", options, Box::new(|cc| Ok(Box::new(Red::new(&cc.egui_ctx)))))
}

/// On a Mac the empty icon keeps the one from the app bundle.
fn window_icon() -> egui::IconData {
    if cfg!(windows) {
        eframe::icon_data::from_png_bytes(include_bytes!("../icon/red.png")).unwrap_or_default()
    } else {
        egui::IconData::default()
    }
}

#[derive(PartialEq)]
enum View {
    Chat,
    Usage,
    Web,
}

struct Red {
    library: Library,
    scan: Option<Receiver<Library>>,
    view: View,
    search: String,
    folder: String,
    title: String,
    talk: Talk,
    logo: egui::TextureHandle,
    /// Gives each opened chat its own scroll position.
    opened: u64,
    draft: String,
    /// Not remembered between launches, so Full control is never on by surprise.
    access: Access,
    show_activity: bool,
    /// Commands and the end of their output, inside the Activity panel.
    show_output: bool,
    show_console: bool,
    run: Option<Run>,
    web: web::Web,
    /// The latest drop of a claude.ai export, and what came of it.
    import: Option<Receiver<Result<String, String>>>,
    /// Red Sync saved a new chat list.
    synced: Receiver<()>,
    imported: Option<Result<String, String>>,
}

impl Red {
    fn new(ctx: &egui::Context) -> Self {
        style(ctx);
        let mut app = Self {
            library: Library::default(),
            scan: None,
            view: View::Chat,
            search: String::new(),
            folder: data::home().display().to_string(),
            title: "New chat".into(),
            talk: Talk::default(),
            logo: logo(ctx),
            opened: 0,
            draft: String::new(),
            access: Access::Ask { accept_edits: false },
            show_activity: true,
            show_output: true,
            show_console: false,
            run: None,
            web: web::Web::default(),
            import: None,
            synced: watch_sync(ctx),
            imported: None,
        };
        app.rescan(ctx);
        app
    }

    fn rescan(&mut self, ctx: &egui::Context) {
        let (tx, rx) = channel();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            _ = tx.send(data::scan(&data::projects_dir()));
            ctx.request_repaint();
        });
        self.scan = Some(rx);
    }

    fn new_chat(&mut self) {
        self.title = "New chat".into();
        self.talk = Talk::default();
        self.opened += 1;
        self.view = View::Chat;
    }

    fn open(&mut self, s: &Session) {
        self.new_chat();
        self.talk.session = Some(s.id.clone());
        self.title = s.title.clone();
        self.folder = s.cwd.clone();
        self.talk.load(&s.path);
        if s.modified.elapsed().is_ok_and(|t| t < Duration::from_secs(300)) {
            self.talk.note(
                "This chat changed in the last 5 minutes. If it's still open in Terminal, close it there before replying here.",
            );
        }
    }

    fn send(&mut self, ctx: &egui::Context) {
        let prompt = self.draft.trim().to_owned();
        if prompt.is_empty() || self.run.is_some() {
            return;
        }
        let folder = match self.folder.trim().strip_prefix('~') {
            Some(rest) => data::home().join(rest.trim_start_matches('/')),
            None => PathBuf::from(self.folder.trim()),
        };
        if !folder.is_dir() {
            self.talk.note(format!("Folder not found: {}", folder.display()));
            return;
        }
        let wake = ctx.clone();
        let session = self.talk.session.as_deref();
        let started = run::start(&prompt, &folder, session, self.access, move || wake.request_repaint());
        match started {
            Ok(run) => {
                if self.talk.session.is_none() {
                    self.title = prompt.lines().next().unwrap_or_default().chars().take(80).collect();
                }
                self.talk.entries.push(Entry::new(Who::User, prompt));
                self.talk.status = "Starting";
                self.draft.clear();
                self.run = Some(run);
            }
            Err(e) => self.talk.note(format!("Could not start Claude: {e}")),
        }
    }

    fn receive(&mut self, ctx: &egui::Context) {
        if let Some(library) = self.scan.as_ref().and_then(|rx| rx.try_recv().ok()) {
            self.web.update(&library);
            self.library = library;
            self.scan = None;
        }
        let Some(run) = &mut self.run else { return };
        let mut done = None;
        while let Ok(event) = run.events.try_recv() {
            match event {
                // Stopping makes Claude report an error, which is not news to the person who pressed Stop.
                Event::Json(v) if run.stopping() && v["type"] == "result" => {}
                Event::Json(v) => {
                    self.talk.apply(&v);
                    if v["type"] == "result" {
                        run.finish();
                    }
                }
                Event::Picture(p) => self.talk.picture(ctx.load_texture("picture", p, egui::TextureOptions::LINEAR)),
                Event::Done { ok, output } => done = Some((ok, output)),
            }
        }
        let Some((ok, output)) = done else { return };
        if run.stopping() {
            self.talk.note("Stopped.");
        } else if !ok {
            let why = if output.trim().is_empty() { "Claude ended early." } else { output.trim() };
            self.talk.note(why);
        }
        self.run = None;
        self.talk.asks.clear();
        self.talk.settle();
        self.rescan(ctx);
    }

    fn sidebar(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            ui.add(egui::Image::new(&self.logo).fit_to_exact_size(egui::vec2(34.0, 34.0)));
            ui.label(RichText::new("Red").size(24.0));
        });
        ui.add_space(4.0);
        ui.horizontal(|ui| {
            glass::pill().show(ui, |ui| {
                ui.selectable_value(&mut self.view, View::Chat, "Chat");
                ui.selectable_value(&mut self.view, View::Usage, "Usage");
                ui.selectable_value(&mut self.view, View::Web, "Web");
            });
        });
        ui.add_space(8.0);
        let search = ui.add(egui::TextEdit::singleline(&mut self.search).hint_text("Search chats").desired_width(f32::INFINITY));
        search.widget_info(|| egui::WidgetInfo::labeled(egui::Role::TextInput, true, "Search chats"));
        ui.add_space(4.0);

        let idle = self.run.is_none();
        let mut open = None;
        let mut start_in = None;
        ui.add_enabled_ui(idle, |ui| {
            ui.horizontal(|ui| {
                if ui.button("New chat").clicked() {
                    start_in = Some(self.folder.clone());
                }
                if ui.button("Refresh").clicked() {
                    self.rescan(ui.ctx());
                }
                if self.scan.is_some() {
                    ui.spinner();
                }
            });
            ui.separator();

            let wanted = self.search.trim().to_lowercase();
            // Newest project first, because sessions are already newest first.
            let mut groups: Vec<(&str, Vec<&Session>)> = vec![];
            for s in self.library.sessions.iter().filter(|s| s.search.contains(&wanted)) {
                match groups.iter_mut().find(|(cwd, _)| *cwd == s.cwd) {
                    Some((_, list)) => list.push(s),
                    None => groups.push((&s.cwd, vec![s])),
                }
            }
            egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
                if groups.is_empty() && self.scan.is_none() {
                    ui.label(RichText::new("No chats found.").color(MUTED));
                }
                for (cwd, list) in groups {
                    ui.add_space(6.0);
                    ui.horizontal(|ui| {
                        if ui.small_button("+").on_hover_text(format!("New chat in {}", pretty(cwd))).clicked() {
                            start_in = Some(cwd.to_owned());
                        }
                        ui.add(egui::Label::new(RichText::new(pretty(cwd)).color(MUTED)).truncate());
                    });
                    for s in list {
                        let selected = self.talk.session.as_ref() == Some(&s.id);
                        let when = DateTime::<Local>::from(s.modified).format("%-d %b %Y, %H:%M").to_string();
                        if ui.add(egui::Button::selectable(selected, s.title.as_str()).truncate()).on_hover_text(when).clicked() {
                            open = Some(s.clone());
                        }
                    }
                }
            });
        });
        if let Some(folder) = start_in {
            self.new_chat();
            self.folder = folder;
        }
        if let Some(s) = open {
            self.open(&s);
        }
    }

    fn access_switch(&mut self, ui: &mut egui::Ui) {
        let mut accept_edits = self.access == Access::Ask { accept_edits: true };
        let asking = matches!(self.access, Access::Ask { .. });
        let full = self.access == Access::Full;
        glass::pill().show(ui, |ui| {
            let off = ui.selectable_label(self.access == Access::Off, "Off");
            if off.on_hover_text("Claude can look, but anything that needs approval is blocked").clicked() {
                self.access = Access::Off;
            }
            let ask = ui.selectable_label(asking, "Ask first");
            if ask.on_hover_text("You get Allow and Deny buttons").clicked() && !asking {
                self.access = Access::Ask { accept_edits: false };
            }
            let name = RichText::new("Full control").color(if full { EMBER } else { TEXT });
            let label = ui.selectable_label(full, name);
            if label.on_hover_text("Commands, files, Chrome and apps, mostly without asking").clicked() {
                self.access = Access::Full;
            }
        });
        if asking {
            if switch(ui, &mut accept_edits, "Auto-accept edits").changed() {
                self.access = Access::Ask { accept_edits };
            }
        } else if full {
            ui.label(RichText::new("Most steps run without asking").color(EMBER));
        }
    }

    /// The step waiting for a decision. The oldest comes first.
    fn ask_card(&mut self, ui: &mut egui::Ui) {
        let (Some(ask), Some(run)) = (self.talk.asks.first(), &mut self.run) else { return };
        let answer = ask_card(ui, ask, self.talk.asks.len() - 1);
        if let Some(allow) = answer {
            run.answer(ask, allow);
            self.talk.asks.remove(0);
            self.talk.status = "Working";
        }
    }

    /// Everything Claude runs and what comes back, like a terminal that only Claude types in.
    fn console(&self, ui: &mut egui::Ui) {
        ui.label(RichText::new("Console").size(18.0));
        ui.separator();
        egui::ScrollArea::both().id_salt("console").auto_shrink(false).stick_to_bottom(true).show(ui, |ui| {
            let steps: Vec<_> = self.talk.activity.iter().filter(|a| matches!(a, Activity::Tool { .. })).collect();
            if steps.is_empty() {
                ui.label(RichText::new("Commands and their output show up here while Claude works.").color(MUTED));
            }
            // shortcut: only the last 60 steps, draw just the visible ones if people need to scroll back further
            for a in &steps[steps.len().saturating_sub(60)..] {
                console_step(ui, a, usize::MAX);
                ui.add_space(8.0);
            }
        });
    }

    fn activity(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            ui.label(RichText::new("Activity").size(18.0));
            if self.run.is_some() {
                ui.label(RichText::new(self.talk.status).color(MUTED));
            }
        });
        switch(ui, &mut self.show_output, "Commands and output");
        ui.separator();
        egui::ScrollArea::vertical().id_salt("activity").auto_shrink(false).stick_to_bottom(true).show(ui, |ui| {
            if self.talk.activity.is_empty() {
                ui.label(RichText::new("Claude's thinking, steps and pictures show up here while it works.").color(MUTED));
            }
            // shortcut: only the last 200, draw just the visible ones if people need to scroll back further
            for a in &self.talk.activity[self.talk.activity.len().saturating_sub(200)..] {
                activity(ui, a, self.show_output);
            }
        });
    }

    fn composer(&mut self, ui: &mut egui::Ui) {
        self.ask_card(ui);
        let box_ = ui.add(
            egui::TextEdit::multiline(&mut self.draft)
                .hint_text("Message Claude")
                .desired_rows(3)
                .desired_width(f32::INFINITY)
                .return_key(KeyboardShortcut::new(Modifiers::SHIFT, Key::Enter)),
        );
        box_.widget_info(|| egui::WidgetInfo::labeled(egui::Role::TextInput, true, "Message Claude"));
        let enter = box_.has_focus() && ui.input(|i| i.key_pressed(Key::Enter) && !i.modifiers.shift);
        let mut send = enter;
        ui.add_space(4.0);
        ui.horizontal(|ui| {
            ui.add_enabled_ui(self.run.is_none(), |ui| self.access_switch(ui));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| match &mut self.run {
                Some(run) => {
                    let label = if run.stopping() { "Force stop" } else { "Stop" };
                    if ui.button(label).clicked() {
                        run.stop();
                    }
                    ui.label(RichText::new(self.talk.status).color(MUTED));
                    ui.spinner();
                }
                None => {
                    let button = egui::Button::new(RichText::new("Send").color(glass::BLACK).strong()).fill(TEXT);
                    send |= ui.add_enabled(!self.draft.trim().is_empty(), button).clicked();
                }
            });
        });
        if send {
            self.send(ui.ctx());
        }
    }

    fn chat(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                switch(ui, &mut self.show_activity, "Activity");
                switch(ui, &mut self.show_console, "Console");
                ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                    ui.add(egui::Label::new(RichText::new(&self.title).size(20.0)).truncate());
                });
            });
        });
        if self.talk.session.is_none() && self.run.is_none() {
            ui.horizontal(|ui| {
                let label = ui.label("Folder");
                ui.add(egui::TextEdit::singleline(&mut self.folder).desired_width(f32::INFINITY)).labelled_by(label.id);
            });
        } else {
            ui.label(RichText::new(pretty(&self.folder)).color(MUTED));
        }
        ui.separator();
        // shortcut: lays out the whole chat, draw only visible messages if long chats scroll slowly
        egui::ScrollArea::vertical().id_salt(self.opened).auto_shrink(false).stick_to_bottom(true).show(ui, |ui| {
            for e in &self.talk.entries {
                message(ui, e);
            }
        });
    }

    fn take_dropped_export(&mut self, ctx: &egui::Context) {
        if let Some(result) = self.import.as_ref().and_then(|rx| rx.try_recv().ok()) {
            self.import = None;
            self.imported = Some(result);
            self.rescan(ctx);
        }
        if self.synced.try_iter().count() > 0 {
            self.rescan(ctx);
        }
        let Some(path) = ctx.input(|i| i.raw.dropped_files.first().map(|f| f.path().to_path_buf())) else { return };
        let (tx, rx) = channel();
        let wake = ctx.clone();
        std::thread::spawn(move || {
            _ = tx.send(online::import(&path));
            wake.request_repaint();
        });
        self.import = Some(rx);
        self.view = View::Web;
    }

    fn web(&mut self, ui: &mut egui::Ui) {
        ui.label(RichText::new("Web").size(20.0));
        if self.import.is_some() {
            ui.label(RichText::new("Reading your Claude export…").color(MUTED));
        } else if let Some(Err(why)) = &self.imported {
            ui.label(RichText::new(why).color(EMBER));
        } else if let Some(Ok(done)) = &self.imported {
            ui.label(RichText::new(done).color(MUTED));
        } else if self.library.online.chats.is_empty() {
            let how = "To add your normal Claude chats, use the Red Sync extension in Chrome. Or drop the .zip of a claude.ai data export here.";
            ui.label(RichText::new(how).color(MUTED));
        }
        let Some(id) = self.web.show(ui, &self.library) else { return };
        if self.run.is_none()
            && let Some(s) = self.library.sessions.iter().find(|s| s.id == id).cloned()
        {
            self.open(&s);
        }
    }

    fn usage(&self, ui: &mut egui::Ui) {
        egui::ScrollArea::vertical().id_salt("usage").auto_shrink(false).show(ui, |ui| {
            ui.label(RichText::new("Token usage").size(20.0).strong());
            ui.label(RichText::new("Counted from the sessions saved on this computer.").color(MUTED));
            ui.add_space(12.0);
            let today = Local::now().date_naive();
            // Quiet days count too, or the time axis would lie.
            let mut days = last_days(today, &self.library.by_day);
            let sum = |f: fn(&Usage) -> u64| self.library.by_day.values().map(f).sum::<u64>();
            let kinds = vec![
                ("Input".to_owned(), sum(|u| u.input)),
                ("Output".to_owned(), sum(|u| u.output)),
                ("Cache write".to_owned(), sum(|u| u.cache_write)),
                ("Cache read".to_owned(), sum(|u| u.cache_read)),
            ];
            let projects = self.library.by_project.iter().map(|(p, u)| (pretty(p), u.total())).collect();
            ui.columns(2, |c| {
                charts::bars(&mut c[0], "All tokens per day", &days, Usage::total);
                charts::bars(&mut c[1], "Tokens Claude wrote per day", &days, |u| u.output);
            });
            ui.add_space(12.0);
            ui.columns(2, |c| {
                charts::pie(&mut c[0], "By project", &charts::top_parts(projects));
                charts::pie(&mut c[1], "By type", &kinds);
            });
            ui.add_space(20.0);
            days.retain(|(_, u)| u.total() > 0);
            days.reverse();
            table(ui, "Day (last 30)", days);
            ui.add_space(20.0);
            table(ui, "Project", self.library.by_project.iter().map(|(p, u)| (pretty(p), *u)).collect());
        });
    }
}

impl eframe::App for Red {
    /// Runs even while the window is hidden, so Claude is never left waiting for a repaint.
    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.receive(ctx);
        self.take_dropped_export(ctx);
    }

    fn clear_color(&self, _visuals: &egui::Visuals) -> [f32; 4] {
        glass::BLACK.to_normalized_gamma_f32()
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let window = ui.max_rect();
        title_bar(ui);
        // Room for the window buttons, which sit on top of the sidebar.
        let pane = glass::pane().outer_margin(8).inner_margin(egui::Margin { left: 12, right: 12, top: 30, bottom: 12 });
        let panel = egui::Panel::left("sidebar").default_size(300.0).show_separator_line(false).frame(pane);
        let rect = panel.show(ui, |ui| self.sidebar(ui)).response.rect;
        glass::edges(ui.painter(), rect.shrink(8.0));
        if self.view == View::Chat {
            if self.show_activity {
                let panel = egui::Panel::right("activity").default_size(300.0).show_separator_line(false);
                let rect = panel.frame(glass::pane().outer_margin(8)).show(ui, |ui| self.activity(ui)).response.rect;
                glass::edges(ui.painter(), rect.shrink(8.0));
            }
            let panel = egui::Panel::bottom("composer").show_separator_line(false).frame(glass::pane().outer_margin(8));
            let rect = panel.show(ui, |ui| self.composer(ui)).response.rect.shrink(8.0);
            glass::edges(ui.painter(), rect);
            if self.show_console {
                let panel = egui::Panel::bottom("console").resizable(true).default_size(220.0).show_separator_line(false);
                let rect = panel.frame(glass::pane().outer_margin(8)).show(ui, |ui| self.console(ui)).response.rect;
                glass::edges(ui.painter(), rect.shrink(8.0));
            }
        }
        if self.access == Access::Full {
            let edge = egui::Stroke::new(1.5, EMBER);
            ui.painter().rect_stroke(window, 10.0, edge, egui::StrokeKind::Inside);
        }
        let clear = egui::Frame::new().inner_margin(egui::Margin { left: 12, right: 12, top: 18, bottom: 4 });
        egui::CentralPanel::default().frame(clear).show(ui, |ui| match self.view {
            View::Chat => self.chat(ui),
            View::Usage => self.usage(ui),
            View::Web => self.web(ui),
        });
    }

    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        if let Some(run) = &mut self.run {
            run.stop();
        }
    }
}

/// The system title bar is hidden, so the top strip moves the window instead.
fn title_bar(ui: &mut egui::Ui) {
    let mut strip = ui.max_rect();
    strip.set_height(28.0);
    let bar = ui.interact(strip, egui::Id::unique("title bar"), egui::Sense::click_and_drag());
    if bar.double_clicked() {
        let maximized = ui.input(|i| i.viewport().maximized.unwrap_or(false));
        ui.ctx().send_viewport_cmd(egui::ViewportCommand::Maximized(!maximized));
    } else if bar.drag_started() {
        ui.ctx().send_viewport_cmd(egui::ViewportCommand::StartDrag);
    }
}

/// A checkbox drawn as a sliding switch.
fn switch(ui: &mut egui::Ui, on: &mut bool, label: &str) -> egui::Response {
    ui.horizontal(|ui| {
        let (rect, mut response) = ui.allocate_exact_size(egui::vec2(34.0, 20.0), egui::Sense::click());
        response = response | ui.add(egui::Label::new(label).selectable(false).sense(egui::Sense::click()));
        if response.clicked() {
            *on = !*on;
            response.mark_changed();
        }
        response.widget_info(|| egui::WidgetInfo::selected(egui::Role::Switch, ui.is_enabled(), *on, label));
        let slide = ui.ctx().animate_bool_responsive(response.id, *on);
        let track = if *on { EMBER.gamma_multiply(0.7) } else { glass::RAISED };
        let edge = egui::Stroke::new(1.0, Color32::from_white_alpha(if response.has_focus() { 220 } else { 60 }));
        ui.painter().rect(rect, 10.0, track, edge, egui::StrokeKind::Inside);
        let x = egui::lerp(rect.left() + 10.0..=rect.right() - 10.0, slide);
        ui.painter().circle_filled(egui::pos2(x, rect.center().y), 7.0, TEXT);
        response
    })
    .inner
}

/// Returns true for Allow and false for Deny once the person has chosen.
fn ask_card(ui: &mut egui::Ui, ask: &Ask, more: usize) -> Option<bool> {
    let mut answer = None;
    ui.label(RichText::new(format!("Allow {}?", ask.tool)).size(18.0));
    let what = data::tool_detail(&ask.input);
    let details = ask.details();
    if what != details {
        ui.label(RichText::new(what).color(MUTED));
    }
    egui::ScrollArea::vertical().id_salt(&ask.id).max_height(150.0).show(ui, |ui| {
        ui.label(RichText::new(details).monospace());
    });
    ui.horizontal(|ui| {
        if ui.add(egui::Button::new(RichText::new("Allow").color(glass::BLACK).strong()).fill(TEXT)).clicked() {
            answer = Some(true);
        }
        if ui.button(RichText::new("Deny").color(EMBER)).clicked() {
            answer = Some(false);
        }
        if more > 0 {
            ui.label(RichText::new(format!("{more} more waiting")).color(MUTED));
        }
    });
    ui.separator();
    answer
}

/// A command and the last lines of what it printed.
fn console_step(ui: &mut egui::Ui, a: &Activity, lines: usize) {
    let Activity::Tool { command, output, step, .. } = a else { return };
    ui.label(RichText::new(command).monospace().color(TEXT));
    let skip = output.lines().count().saturating_sub(lines);
    let text = match step {
        Step::Running => "running…".into(),
        _ if output.is_empty() => "(no output)".into(),
        _ if skip > 0 => format!("…\n{}", output.lines().skip(skip).collect::<Vec<_>>().join("\n")),
        _ => output.clone(),
    };
    let ink = if *step == Step::Failed { EMBER } else { MUTED };
    ui.label(RichText::new(text).monospace().color(ink));
}

fn activity(ui: &mut egui::Ui, a: &Activity, show_output: bool) {
    match a {
        // Some models think without sharing any text.
        Activity::Thinking(text) if text.trim().is_empty() => {}
        Activity::Thinking(text) => {
            ui.add_space(8.0);
            ui.label(RichText::new("💭 Thinking"));
            ui.label(RichText::new(text.trim()).color(MUTED));
        }
        Activity::Tool { name, detail, step, .. } => {
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                ui.label(format!("{} {name}", icon(name)));
                match step {
                    Step::Running => _ = ui.label("running"),
                    Step::Done => _ = ui.label(RichText::new("done").color(MUTED)),
                    Step::Failed => _ = ui.label(RichText::new("didn't work").color(EMBER)),
                }
            });
            if !detail.is_empty() {
                ui.label(RichText::new(detail).color(MUTED));
            }
            if show_output {
                console_step(ui, a, 8);
            }
        }
        Activity::Picture(texture) => {
            ui.add_space(8.0);
            ui.add(egui::Image::new(texture).max_width(ui.available_width()).corner_radius(10));
        }
    }
}

fn icon(tool: &str) -> &'static str {
    match tool {
        "Bash" | "Monitor" => "💻",
        "Read" => "📄",
        "Write" | "Edit" | "NotebookEdit" => "📝",
        "Glob" | "Grep" | "ToolSearch" => "🔍",
        "WebFetch" | "WebSearch" => "🌐",
        "Agent" => "🤖",
        t if t.contains("chrome") => "🌐",
        _ => "🔧",
    }
}

fn message(ui: &mut egui::Ui, e: &Entry) {
    ui.add_space(6.0);
    match e.who {
        Who::User => {
            glass::card().inner_margin(10).show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.label(&e.text);
            });
        }
        Who::Claude => _ = ui.label(&e.text),
        Who::Note => _ = ui.label(RichText::new(&e.text).color(EMBER)),
    }
}

/// Reports when the saved list of normal Claude chats changes, since another copy of Red writes it.
fn watch_sync(ctx: &egui::Context) -> Receiver<()> {
    let (tx, rx) = channel();
    let ctx = ctx.clone();
    std::thread::spawn(move || {
        let mut seen = online::last_change();
        loop {
            std::thread::sleep(Duration::from_secs(3));
            let now = online::last_change();
            if now != seen {
                seen = now;
                if tx.send(()).is_err() {
                    return;
                }
                ctx.request_repaint();
            }
        }
    });
    rx
}

/// The 30 days up to today, oldest first.
fn last_days(today: NaiveDate, by_day: &BTreeMap<NaiveDate, Usage>) -> Vec<(String, Usage)> {
    let days = (0..30).rev().map(|ago| today - Days::new(ago));
    days.map(|d| (d.format("%-d %b %Y").to_string(), by_day.get(&d).copied().unwrap_or_default())).collect()
}

fn table(ui: &mut egui::Ui, name: &str, rows: Vec<(String, Usage)>) {
    let most = rows.iter().map(|(_, u)| u.total()).max().unwrap_or(0).max(1);
    egui::Grid::new(name).num_columns(7).spacing([18.0, 8.0]).show(ui, |ui| {
        for head in [name, "Input", "Output", "Cache write", "Cache read", "Total", ""] {
            ui.label(RichText::new(head).color(MUTED));
        }
        ui.end_row();
        for (label, u) in rows {
            ui.label(label);
            for n in [u.input, u.output, u.cache_write, u.cache_read, u.total()] {
                ui.label(short(n));
            }
            ui.add(egui::ProgressBar::new(u.total() as f32 / most as f32).desired_width(120.0).desired_height(8.0).fill(EMBER));
            ui.end_row();
        }
    });
}

fn style(ctx: &egui::Context) {
    ctx.set_theme(egui::Theme::Dark);
    // The Mac's own typeface, read from the system. Without it egui's font is used.
    if let Ok(font) = std::fs::read("/System/Library/Fonts/SFNS.ttf") {
        let first = egui::InsertFontFamily { family: egui::FontFamily::Proportional, priority: egui::FontPriority::Highest };
        ctx.add_font(egui::FontInsert::new("San Francisco", egui::FontData::from_owned(font), vec![first]));
    }
    ctx.all_styles_mut(|s| {
        for font in s.text_styles.values_mut() {
            font.size *= 1.08;
        }
        s.spacing.button_padding = egui::vec2(10.0, 5.0);
        let v = &mut s.visuals;
        v.panel_fill = glass::BLACK;
        v.extreme_bg_color = glass::BLACK;
        v.override_text_color = Some(TEXT);
        v.selection.bg_fill = Color32::from_rgb(0x4A, 0x12, 0x13);
        v.selection.stroke.color = EMBER;
        v.window_fill = glass::RAISED;
        v.window_stroke = egui::Stroke::new(1.0, glass::BLOOD);
        v.popup_shadow.color = glass::BLOOD;
        v.menu_corner_radius = 12.into();
        let edge = Color32::from_rgb(0x4A, 0x12, 0x13);
        let w = &mut v.widgets;
        for (state, fill, edge) in [
            (&mut w.noninteractive, glass::SURFACE, glass::BLOOD),
            (&mut w.inactive, glass::RAISED, Color32::from_rgb(0x34, 0x12, 0x13)),
            (&mut w.hovered, Color32::from_rgb(0x1A, 0x12, 0x15), edge),
            (&mut w.active, Color32::from_rgb(0x26, 0x10, 0x12), EMBER),
            (&mut w.open, Color32::from_rgb(0x1A, 0x12, 0x15), edge),
        ] {
            state.corner_radius = 14.into();
            state.weak_bg_fill = fill;
            state.bg_fill = fill;
            state.bg_stroke = egui::Stroke::new(1.0, edge);
            // Buttons keep their size under the pointer, so nothing jumps.
            state.expansion = 0.0;
        }
    });
}

fn logo(ctx: &egui::Context) -> egui::TextureHandle {
    let icon = image::load_from_memory(include_bytes!("../icon/red.png")).expect("the bundled logo is a valid PNG");
    let small = icon.thumbnail(136, 136).into_rgba8();
    let pixels = egui::ColorImage::from_rgba_unmultiplied([small.width() as usize, small.height() as usize], &small);
    ctx.load_texture("logo", pixels, egui::TextureOptions::LINEAR)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn last_days_end_today_and_keep_quiet_days() {
        let today = NaiveDate::from_ymd_opt(2026, 3, 2).unwrap();
        let busy = Usage { output: 5, ..Default::default() };
        let days = last_days(today, &BTreeMap::from([(today, busy)]));
        assert_eq!((days.len(), days[0].0.as_str()), (30, "1 Feb 2026"));
        assert_eq!(days[28], ("1 Mar 2026".into(), Usage::default()));
        assert_eq!(days[29], ("2 Mar 2026".into(), busy));
    }
}
