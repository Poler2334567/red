//! The 3D web: every project and chat as a ball with its name in it. Click one to fly to it and see what it is.
use crate::charts::short;
use crate::data::{Library, pretty};
use crate::glass::{self, MUTED, TEXT};
use crate::os;
use chrono::{DateTime, Local};
use eframe::egui::text::LayoutJob;
use eframe::egui::{self, Align, Align2, Color32, FontId, PointerButton, Pos2, Rect, RichText, Sense, Stroke, Vec2, vec2};
use std::collections::HashMap;
use std::f32::consts::PI;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

/// Normal Claude chats.
const ORANGE: Color32 = Color32::from_rgb(0xDE, 0x7A, 0x35);
/// Dark enough for off-white names to read on.
const RUST: Color32 = Color32::from_rgb(0x4E, 0x25, 0x0C);
/// Claude Code: the interface's own blood red, with a rim bright enough to see on black.
const ROSE: Color32 = Color32::from_rgb(0xB3, 0x20, 0x3A);

/// The smallest chat ball, in pixels from its middle, that gets its name written in it.
const READABLE: f32 = 26.0;

/// How quickly the camera flies to a clicked ball.
const GLIDE: f32 = 7.0;

type Point = [f32; 3];

#[derive(Clone, Copy, PartialEq, Debug)]
enum Kind {
    Claude,
    Code,
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Level {
    Hub,
    Project,
    Chat,
}

impl Level {
    fn radius(self) -> f32 {
        match self {
            Level::Hub => 0.3,
            Level::Project => 0.2,
            Level::Chat => 0.1,
        }
    }
}

/// What a ball stands for.
#[derive(Clone, PartialEq, Debug)]
enum Thing {
    Hub(Kind),
    /// A folder that Claude Code worked in.
    Folder(String),
    Session(String),
    OnlineProject(String),
    /// Claude chats that belong to no project.
    Loose,
    OnlineChat(String),
}

struct Knot {
    label: String,
    at: Point,
    kind: Kind,
    level: Level,
    /// How far its branches reach, so the camera knows how close to go.
    reach: f32,
    thing: Thing,
}

/// What the info window says, read once when a ball is clicked.
struct Info {
    thing: Thing,
    title: String,
    rows: Vec<(&'static str, String)>,
    /// What is inside a folder.
    inside: Vec<String>,
    show: Option<PathBuf>,
    link: Option<String>,
}

/// A rotation. Unlike two angles, it has no top or bottom to get stuck at.
#[derive(Clone, Copy)]
struct Turn {
    w: f32,
    v: Point,
}

impl Turn {
    fn new(axis: Point, angle: f32) -> Self {
        let (sin, cos) = (angle / 2.0).sin_cos();
        Self { w: cos, v: axis.map(|a| a * sin) }
    }

    /// This turn, then `next`. Scaled back to length 1, or rounding would slowly stretch the web.
    fn then(self, next: Self) -> Self {
        let c = cross(next.v, self.v);
        let w = next.w * self.w - (0..3).map(|i| next.v[i] * self.v[i]).sum::<f32>();
        let v: Point = std::array::from_fn(|i| next.w * self.v[i] + self.w * next.v[i] + c[i]);
        let length = (w * w + v.iter().map(|a| a * a).sum::<f32>()).sqrt();
        Self { w: w / length, v: v.map(|a| a / length) }
    }

    fn back(self) -> Self {
        Self { w: self.w, v: self.v.map(|a| -a) }
    }

    fn apply(self, p: Point) -> Point {
        let t = cross(self.v, p).map(|a| a * 2.0);
        let u = cross(self.v, t);
        std::array::from_fn(|i| p[i] + self.w * t[i] + u[i])
    }
}

fn cross(a: Point, b: Point) -> Point {
    [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
}

pub struct Web {
    knots: Vec<Knot>,
    /// Spokes, as pairs of knots.
    spokes: Vec<(usize, usize)>,
    /// Strands spun between neighbouring spokes, which is what makes it look like a web.
    strands: Vec<(Point, Point, Kind)>,
    /// Half the size of the whole web.
    reach: f32,
    turn: Turn,
    /// The point the camera looks at and turns around.
    center: Point,
    zoom: f32,
    /// Where the camera is flying: a point and how much around it to show. No size means everything.
    goal: Option<(Point, Option<f32>)>,
    picked: Option<Info>,
}

impl Default for Web {
    fn default() -> Self {
        Self {
            knots: vec![],
            spokes: vec![],
            strands: vec![],
            reach: 1.0,
            turn: Turn::new([0.0, 1.0, 0.0], 0.4).then(Turn::new([1.0, 0.0, 0.0], 0.3)),
            center: [0.0; 3],
            zoom: 1.0,
            goal: None,
            picked: None,
        }
    }
}

/// Even spacing over a sphere.
fn on_sphere(center: Point, radius: f32, i: usize, count: usize) -> Point {
    let y = 1.0 - 2.0 * (i as f32 + 0.5) / count as f32;
    let ring = (1.0 - y * y).sqrt();
    let angle = i as f32 * PI * (3.0 - 5.0_f32.sqrt());
    [center[0] + radius * ring * angle.cos(), center[1] + radius * y, center[2] + radius * ring * angle.sin()]
}

/// How far chats sit from their project: wide enough that the balls keep gaps to see through.
fn chat_distance(chats: usize) -> f32 {
    let (project, chat) = (Level::Project.radius(), Level::Chat.radius());
    (chat * (chats as f32).sqrt()).max(project + chat * 2.0)
}

/// How far projects sit from their hub, and how far the outermost chat reaches.
fn spread(groups: &[Group]) -> (f32, f32) {
    let Some(most) = groups.iter().map(|g| g.chats.len()).max() else { return (0.0, 0.0) };
    let cluster = chat_distance(most) + Level::Chat.radius();
    // Neighbours on the sphere are at least 3.09 / sqrt(count) of its radius apart.
    let distance = (Level::Hub.radius() + cluster).max(2.0 * cluster * (groups.len() as f32).sqrt() / 3.09);
    (distance, distance + cluster)
}

struct Group {
    name: String,
    thing: Thing,
    chats: Vec<(String, Thing)>,
}

/// The camera for one frame.
struct View {
    turn: Turn,
    center: Point,
    /// From the camera to `center`.
    distance: f32,
    /// Pixels per unit, one unit in front of the camera.
    lens: f32,
    middle: Pos2,
}

impl View {
    /// Screen position, and pixels per unit there. None when beside or behind the camera.
    fn place(&self, p: Point) -> Option<(Pos2, f32)> {
        let [x, y, z] = self.turn.apply(std::array::from_fn(|i| p[i] - self.center[i]));
        let depth = self.distance + z;
        (depth > self.distance * 0.62).then(|| (self.middle + vec2(x, y) * (self.lens / depth), self.lens / depth))
    }

    /// 1 at the point looked at, lower behind it.
    fn light(&self, scale: f32) -> f32 {
        (scale * self.distance / self.lens).clamp(0.35, 1.0)
    }
}

impl Web {
    /// Rebuilds the knots and keeps the camera where it is.
    pub fn update(&mut self, library: &Library) {
        self.knots.clear();
        self.spokes.clear();
        self.strands.clear();
        let mut code: Vec<Group> = vec![];
        for s in &library.sessions {
            let chat = (s.title.clone(), Thing::Session(s.id.clone()));
            let thing = Thing::Folder(s.cwd.clone());
            match code.iter_mut().find(|g| g.thing == thing) {
                Some(g) => g.chats.push(chat),
                None => code.push(Group { name: pretty(&s.cwd), thing, chats: vec![chat] }),
            }
        }
        let claude = online_groups(library);
        let (left, right) = (spread(&claude).1, spread(&code).1);
        self.reach = (left + right).max(1.0);
        self.spin(Kind::Claude, "Claude", [-right, 0.0, 0.0], claude);
        self.spin(Kind::Code, "Claude Code", [left, 0.0, 0.0], code);
    }

    fn knot(&mut self, label: String, at: Point, kind: Kind, level: Level, reach: f32, thing: Thing) -> usize {
        self.knots.push(Knot { label, at, kind, level, reach, thing });
        self.knots.len() - 1
    }

    fn spin(&mut self, kind: Kind, name: &str, center: Point, groups: Vec<Group>) {
        if groups.is_empty() {
            return;
        }
        let (distance, reach) = spread(&groups);
        let hub = self.knot(name.into(), center, kind, Level::Hub, reach, Thing::Hub(kind));
        let count = groups.len();
        let mut ends = vec![];
        for (i, group) in groups.into_iter().enumerate() {
            let at = on_sphere(center, distance, i, count);
            let count = group.chats.len();
            let size = chat_distance(count);
            let project = self.knot(group.name, at, kind, Level::Project, size + Level::Chat.radius(), group.thing);
            self.spokes.push((hub, project));
            ends.push(at);
            let mut chat_ends = vec![];
            for (i, (label, thing)) in group.chats.into_iter().enumerate() {
                let end = on_sphere(at, size, i, count);
                let chat = self.knot(label, end, kind, Level::Chat, Level::Chat.radius() * 2.5, thing);
                self.spokes.push((project, chat));
                chat_ends.push(end);
            }
            self.weave(kind, at, &chat_ends, &[0.6, 1.0]);
        }
        self.weave(kind, center, &ends, &[0.3, 0.5, 0.7]);
    }

    /// Joins each spoke to the next one at the given fractions of its length.
    fn weave(&mut self, kind: Kind, center: Point, ends: &[Point], rings: &[f32]) {
        let along = |end: Point, part: f32| std::array::from_fn(|i| center[i] + (end[i] - center[i]) * part);
        for (i, &end) in ends.iter().enumerate().skip(1) {
            self.strands.extend(rings.iter().map(|&r| (along(ends[i - 1], r), along(end, r), kind)));
        }
        if ends.len() > 2 {
            self.strands.extend(rings.iter().map(|&r| (along(ends[ends.len() - 1], r), along(ends[0], r), kind)));
        }
    }

    /// Flies to a ball and opens its info window.
    fn pick(&mut self, i: usize, library: &Library) {
        let knot = &self.knots[i];
        self.goal = Some((knot.at, Some(knot.reach)));
        self.picked = Some(info(knot, library));
    }

    /// Turns with the left button, moves with the right, zooms with the wheel.
    fn steer(&mut self, ui: &egui::Ui, response: &egui::Response, size: Vec2) -> View {
        let scale = (size.x / 2.0).min(size.y / 1.3) / self.reach;
        let far = self.reach * 3.0;
        let drag = response.drag_delta();
        if response.dragged_by(PointerButton::Primary) {
            let turn = |axis, by: f32| Turn::new(axis, by * 0.008);
            self.turn = self.turn.then(turn([0.0, 1.0, 0.0], -drag.x)).then(turn([1.0, 0.0, 0.0], drag.y));
        }
        if response.dragged_by(PointerButton::Secondary) {
            self.goal = None;
            let by = self.turn.back().apply([drag.x, drag.y, 0.0]);
            self.center = std::array::from_fn(|i| {
                (self.center[i] - by[i] / (scale * self.zoom)).clamp(-self.reach, self.reach)
            });
        }
        if response.contains_pointer() {
            let (scroll, pinch) = ui.input(|i| (i.smooth_scroll_delta().y, i.zoom_delta()));
            if scroll != 0.0 || pinch != 1.0 {
                self.goal = None;
                self.zoom = (self.zoom * pinch * (scroll * 0.004).exp()).clamp(0.4, 60.0);
            }
        }
        if let Some((to, around)) = self.goal {
            let zoom = around.map_or(1.0, |r| 0.42 * size.min_elem() / (r * scale)).clamp(0.4, 60.0);
            let step = 1.0 - (-ui.input(|i| i.stable_dt.min(0.1)) * GLIDE).exp();
            self.center = std::array::from_fn(|i| self.center[i] + (to[i] - self.center[i]) * step);
            self.zoom *= (zoom / self.zoom).powf(step);
            let left = (0..3).map(|i| (to[i] - self.center[i]).abs()).sum::<f32>() * scale * zoom;
            if left < 0.5 && (zoom / self.zoom - 1.0).abs() < 0.002 {
                (self.center, self.zoom, self.goal) = (to, zoom, None);
            }
            ui.ctx().request_repaint();
        }
        let middle = response.rect.center();
        View { turn: self.turn, center: self.center, distance: far / self.zoom, lens: scale * far, middle }
    }

    /// Draws the web. Returns the session to open, if its button was pressed.
    pub fn show(&mut self, ui: &mut egui::Ui, library: &Library) -> Option<String> {
        if legend(ui) {
            self.goal = Some(([0.0; 3], None));
        }
        let (area, response) = ui.allocate_exact_size(ui.available_size(), Sense::click_and_drag());
        let view = self.steer(ui, &response, area.size());
        let painter = ui.painter().with_clip_rect(area);

        let placed: Vec<Option<(Pos2, f32)>> = self.knots.iter().map(|k| view.place(k.at)).collect();
        // Farthest first, so nearer balls cover the ones behind them.
        let mut balls: Vec<(usize, Pos2, f32, f32)> = placed.iter().enumerate().filter_map(|(i, p)| {
            let (at, scale) = (*p)?;
            Some((i, at, self.knots[i].level.radius() * scale, scale))
        }).collect();
        let picked = self.picked.as_ref().and_then(|p| self.knots.iter().position(|k| k.thing == p.thing));
        // The picked ball goes on top of everything.
        balls.sort_by(|a, b| (picked == Some(a.0)).cmp(&(picked == Some(b.0))).then(a.3.total_cmp(&b.3)));
        let hovered = response.hover_pos().and_then(|p| {
            balls.iter().rev().find(|(_, at, radius, _)| at.distance(p) < radius.max(6.0)).map(|b| b.0)
        });

        for &(a, b, kind) in &self.strands {
            if let (Some((a, near)), Some((b, _))) = (view.place(a), view.place(b)) {
                painter.line_segment([a, b], Stroke::new(1.0, dim(color(kind), 0.4 * view.light(near))));
            }
        }
        for &(a, b) in &self.spokes {
            if let (Some((from, near)), Some((to, _))) = (placed[a], placed[b]) {
                let lit = [hovered, picked].iter().flatten().any(|i| *i == a || *i == b);
                let strength = if lit { 1.0 } else { 0.6 * view.light(near) };
                let stroke = Stroke::new(if lit { 2.0 } else { 1.0 }, dim(color(self.knots[a].kind), strength));
                painter.line_segment([from, to], stroke);
            }
        }
        // From afar chats have no names, so hubs and projects write theirs over them.
        let over = |i: usize, scale: f32| self.knots[i].level != Level::Chat && Level::Chat.radius() * scale < READABLE;
        for &(i, at, radius, scale) in &balls {
            let (knot, light) = (&self.knots[i], view.light(scale));
            let marked = hovered == Some(i) || picked == Some(i);
            let rim = if marked { TEXT } else { dim(color(knot.kind), light) };
            let width = (radius * 0.04).clamp(1.2, 4.0);
            painter.circle(at, radius, dim(fill(knot.kind), light), Stroke::new(width, rim));
            if !over(i, scale) && area.expand(radius).contains(at) {
                name(&painter, knot, at, radius, dim(TEXT, 0.4 + 0.6 * light));
            }
        }
        for &(i, at, radius, scale) in balls.iter().filter(|b| over(b.0, b.3)) {
            name(&painter, &self.knots[i], at, radius, dim(TEXT, 0.4 + 0.6 * view.light(scale)));
        }

        if let Some(i) = hovered {
            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
            if response.clicked() {
                self.pick(i, library);
            }
            response.on_hover_text_at_pointer(&self.knots[i].label);
        }
        self.window(ui.ctx(), area)
    }

    /// The info window. Returns the session to open.
    fn window(&mut self, ctx: &egui::Context, area: Rect) -> Option<String> {
        let info = self.picked.as_ref()?;
        let (mut open, mut chat) = (true, None);
        egui::Window::new(&info.title)
            .id(egui::Id::unique("web info"))
            .open(&mut open)
            .frame(glass::pane())
            .default_pos(area.right_top() + vec2(-330.0, 10.0))
            .default_width(300.0)
            .constrain_to(area)
            .resizable(false)
            .collapsible(false)
            .show(ctx, |ui| {
                for (what, value) in &info.rows {
                    ui.add_space(4.0);
                    ui.label(RichText::new(*what).color(MUTED).small());
                    ui.add(egui::Label::new(value).wrap().selectable(true));
                }
                if !info.inside.is_empty() {
                    ui.label(RichText::new("Inside").color(MUTED).small());
                    egui::ScrollArea::vertical().max_height(160.0).show(ui, |ui| {
                        for name in &info.inside {
                            ui.add(egui::Label::new(name).truncate());
                        }
                    });
                }
                ui.add_space(6.0);
                ui.horizontal_wrapped(|ui| {
                    if let Thing::Session(id) = &info.thing
                        && ui.button("Open chat").clicked()
                    {
                        chat = Some(id.clone());
                    }
                    if let Some(path) = &info.show
                        && ui.button(format!("Show in {}", os::FILES)).clicked()
                    {
                        os::reveal(path);
                    }
                    if let Some(link) = &info.link
                        && ui.button("Open on claude.ai").clicked()
                    {
                        ui.ctx().open_url(egui::OpenUrl::new_tab(link));
                    }
                });
            });
        if !open {
            self.picked = None;
        }
        chat
    }
}

fn color(kind: Kind) -> Color32 {
    match kind {
        Kind::Claude => ORANGE,
        Kind::Code => ROSE,
    }
}

fn fill(kind: Kind) -> Color32 {
    match kind {
        Kind::Claude => RUST,
        Kind::Code => glass::BLOOD,
    }
}

/// Darker but still solid, so lines do not show through.
fn dim(c: Color32, strength: f32) -> Color32 {
    let part = |v: u8| (f32::from(v) * strength) as u8;
    Color32::from_rgb(part(c.r()), part(c.g()), part(c.b()))
}

/// The font size at which a name fits inside a ball.
fn fitting(label: &str, radius: f32) -> f32 {
    let (width, height) = (radius * 1.5, radius * 1.3);
    let letters = label.chars().count().max(1) as f32;
    let longest = label.split_whitespace().map(|w| w.chars().count()).max().unwrap_or(1).max(3) as f32;
    // A letter is about 0.55 of the size wide, up to 0.65 in a single word, and a line 1.25 high. Wrapping wastes about a quarter.
    let one_word = width / (longest * 0.65);
    let whole = (width * height / (letters * 0.55 * 1.25 * 1.25)).sqrt();
    // Whole sizes only, because every new size has to be drawn from scratch.
    one_word.min(whole).min(height / 1.25).min(40.0).floor()
}

/// Writes the name in its ball. Too small to read there, it goes under a hub or project, or waits for a hover.
fn name(painter: &egui::Painter, knot: &Knot, at: Pos2, radius: f32, ink: Color32) {
    let mut size = fitting(&knot.label, radius);
    if size < 10.0 {
        if knot.level != Level::Chat {
            let below = at + vec2(0.0, radius + 3.0);
            painter.text(below, Align2::CENTER_TOP, shorten(&knot.label), FontId::proportional(13.0), ink);
            return;
        }
        if radius < READABLE {
            return;
        }
        size = 10.0;
    }
    let layout = |size: f32| {
        let mut job = LayoutJob::simple(knot.label.clone(), FontId::proportional(size), ink, radius * 1.55);
        job.halign = Align::Center;
        job.wrap.max_rows = ((radius * 1.45 / (size * 1.25)) as usize).max(1);
        painter.layout_job(job)
    };
    let mut text = layout(size);
    while text.elided && size > 10.0 {
        size -= 1.0;
        text = layout(size);
    }
    painter.galley(at - vec2(0.0, text.size().y / 2.0), text, ink);
}

fn shorten(label: &str) -> String {
    if label.chars().count() <= 28 {
        return label.into();
    }
    format!("{}…", label.chars().take(27).collect::<String>())
}

/// Says what the colours and buttons do. Returns whether to show everything again.
fn legend(ui: &mut egui::Ui) -> bool {
    let shown = ui.horizontal_wrapped(|ui| {
        for (kind, name) in [(Kind::Claude, "Claude chats and projects"), (Kind::Code, "Claude Code projects")] {
            let (dot, _) = ui.allocate_exact_size(vec2(12.0, 12.0), Sense::hover());
            ui.painter().circle(dot.center(), 5.0, fill(kind), Stroke::new(1.5, color(kind)));
            ui.label(name);
            ui.add_space(10.0);
        }
        let all = ui.button("Show all").clicked();
        ui.label(RichText::new("Left drag turns, right drag moves, scroll zooms, click a ball for info").color(MUTED));
        all
    });
    shown.inner
}

fn when(time: SystemTime) -> String {
    DateTime::<Local>::from(time).format("%-d %b %Y, %-I:%M %p").to_string()
}

fn info(knot: &Knot, library: &Library) -> Info {
    let (mut rows, mut inside, mut show, mut link) = (vec![], vec![], None, None);
    let online = &library.online;
    match &knot.thing {
        Thing::Hub(Kind::Claude) => {
            rows.push(("Projects", online.projects.len().to_string()));
            rows.push(("Chats", online.chats.len().to_string()));
            link = Some("https://claude.ai/recents".into());
        }
        Thing::Hub(Kind::Code) => {
            rows.push(("Projects", library.by_project.len().to_string()));
            rows.push(("Chats", library.sessions.len().to_string()));
            let tokens = library.by_project.iter().map(|(_, u)| u.total()).sum();
            rows.push(("Tokens used", short(tokens)));
        }
        Thing::Folder(cwd) => {
            rows.push(("Folder", pretty(cwd)));
            let chats: Vec<_> = library.sessions.iter().filter(|s| s.cwd == *cwd).collect();
            rows.push(("Chats", chats.len().to_string()));
            if let Some(last) = chats.iter().map(|s| s.modified).max() {
                rows.push(("Last used", when(last)));
            }
            if let Some((_, used)) = library.by_project.iter().find(|(p, _)| p == cwd) {
                rows.push(("Tokens used", short(used.total())));
            }
            match folder(Path::new(cwd)) {
                Ok(names) => {
                    rows.push(("Items", names.len().to_string()));
                    inside = names;
                    show = Some(cwd.into());
                }
                Err(e) => rows.push(("Could not open the folder", e.to_string())),
            }
        }
        Thing::Session(id) => {
            if let Some(s) = library.sessions.iter().find(|s| s.id == *id) {
                rows.push(("Project folder", pretty(&s.cwd)));
                rows.push(("Last used", when(s.modified)));
                rows.push(("Chat file", pretty(&s.path.to_string_lossy())));
                if let Ok(file) = fs::metadata(&s.path) {
                    rows.push(("Size", format!("{}B", short(file.len()))));
                }
                show = Some(s.path.clone());
            }
        }
        Thing::OnlineProject(id) => {
            let chats = online.chats.values().filter(|c| c.project.as_ref() == Some(id)).count();
            rows.push(("Chats", chats.to_string()));
            rows.push(("Stored", "On claude.ai, not on this computer".into()));
            link = Some(format!("https://claude.ai/project/{id}"));
        }
        Thing::Loose => {
            rows.push(("What this is", "Claude chats that are not in a project".into()));
            let known = |p: &Option<String>| p.as_ref().is_some_and(|p| online.projects.contains_key(p));
            rows.push(("Chats", online.chats.values().filter(|c| !known(&c.project)).count().to_string()));
            link = Some("https://claude.ai/recents".into());
        }
        Thing::OnlineChat(id) => {
            let project = online.chats.get(id).and_then(|c| online.projects.get(c.project.as_ref()?));
            rows.push(("Project", project.map_or("None", |p| p).to_string()));
            rows.push(("Stored", "On claude.ai, not on this computer".into()));
            link = Some(format!("https://claude.ai/chat/{id}"));
        }
    }
    Info { thing: knot.thing.clone(), title: shorten(&knot.label), rows, inside, show, link }
}

/// The names in a folder, folders first, without hidden ones.
// shortcut: read while drawing, so a slow network folder would pause the window, use a thread if that happens
fn folder(path: &Path) -> std::io::Result<Vec<String>> {
    let mut names: Vec<(bool, String)> = fs::read_dir(path)?
        .flatten()
        .map(|e| (!e.file_type().is_ok_and(|t| t.is_dir()), e.file_name().to_string_lossy().into_owned()))
        .filter(|(_, name)| !name.starts_with('.'))
        .collect();
    names.sort_by_cached_key(|(file, name)| (*file, name.to_lowercase()));
    Ok(names.into_iter().map(|(file, name)| if file { name } else { format!("{name}/") }).collect())
}

fn online_groups(library: &Library) -> Vec<Group> {
    let online = &library.online;
    let group = |(id, name): (&String, &String)| Group {
        name: name.clone(),
        thing: Thing::OnlineProject(id.clone()),
        chats: vec![],
    };
    let mut groups: Vec<Group> = online.projects.iter().map(group).collect();
    let index: HashMap<&String, usize> = online.projects.keys().enumerate().map(|(i, id)| (id, i)).collect();
    let mut loose = vec![];
    for (id, chat) in &online.chats {
        let entry = (chat.name.clone(), Thing::OnlineChat(id.clone()));
        match chat.project.as_ref().and_then(|p| index.get(p)) {
            Some(&i) => groups[i].chats.push(entry),
            None => loose.push(entry),
        }
    }
    if !loose.is_empty() {
        groups.push(Group { name: "Chats".into(), thing: Thing::Loose, chats: loose });
    }
    groups
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::online::{OnlineChat, OnlineChats};

    fn sample() -> (Web, Library) {
        let mut online = OnlineChats::default();
        online.projects.insert("p".into(), "Boat".into());
        for (id, project) in [("a", Some("p")), ("b", Some("gone")), ("c", None)] {
            online.chats.insert(id.into(), OnlineChat { name: id.into(), project: project.map(Into::into) });
        }
        for i in 0..70 {
            online.chats.insert(format!("n{i}"), OnlineChat { name: "x".into(), project: None });
        }
        let library = Library { online, ..Default::default() };
        let mut web = Web::default();
        web.update(&library);
        (web, library)
    }

    #[test]
    fn online_chats_join_their_project_or_the_loose_group() {
        let (web, _) = sample();
        let count = |level| web.knots.iter().filter(|k| k.level == level && k.kind == Kind::Claude).count();
        assert_eq!((count(Level::Hub), count(Level::Project), count(Level::Chat)), (1, 2, 73));
        assert!(web.knots.iter().all(|k| k.at.iter().all(|v| v.is_finite())));
    }

    #[test]
    fn balls_do_not_overlap() {
        let (web, _) = sample();
        for (i, a) in web.knots.iter().enumerate() {
            for b in &web.knots[i + 1..] {
                let apart = (0..3).map(|i| (a.at[i] - b.at[i]).powi(2)).sum::<f32>().sqrt();
                assert!(apart > a.level.radius() + b.level.radius(), "{} and {}: {apart}", a.label, b.label);
            }
        }
    }

    #[test]
    fn turning_goes_all_the_way_round_both_ways() {
        for axis in [[0.0, 1.0, 0.0], [1.0, 0.0, 0.0]] {
            let start = [0.3, -0.5, 0.8];
            let mut turn = Turn::new(axis, 0.0);
            for step in 1..=100 {
                turn = turn.then(Turn::new(axis, PI / 50.0));
                if step == 50 {
                    // Half way round, the back is in front.
                    assert!((turn.apply(start)[2] + 0.8).abs() < 1e-3);
                }
            }
            let end = turn.apply(start);
            assert!((0..3).all(|i| (end[i] - start[i]).abs() < 1e-3), "{end:?}");
        }
        // Dragging right turns the front (negative z) to the right, dragging down turns it down.
        assert!(Turn::new([0.0, 1.0, 0.0], -0.1).apply([0.0, 0.0, -1.0])[0] > 0.0);
        assert!(Turn::new([1.0, 0.0, 0.0], 0.1).apply([0.0, 0.0, -1.0])[1] > 0.0);
    }

    #[test]
    fn picking_describes_the_ball() {
        let (mut web, mut library) = sample();
        let at = |web: &Web, thing: &Thing| web.knots.iter().position(|k| k.thing == *thing).unwrap();
        web.pick(at(&web, &Thing::OnlineChat("a".into())), &library);
        let info = web.picked.as_ref().unwrap();
        assert_eq!(info.rows[0], ("Project", "Boat".into()));
        assert_eq!(info.link.as_deref(), Some("https://claude.ai/chat/a"));

        let dir = std::env::temp_dir().join(format!("red-web-{}", std::process::id()));
        fs::create_dir_all(dir.join("sub")).unwrap();
        fs::write(dir.join("a.txt"), "hi").unwrap();
        fs::write(dir.join(".hidden"), "").unwrap();
        let cwd = dir.to_string_lossy().into_owned();
        library.sessions.push(crate::data::Session {
            id: "s".into(),
            title: "t".into(),
            cwd: cwd.clone(),
            path: dir.join("a.txt"),
            modified: SystemTime::now(),
            search: String::new(),
        });
        web.update(&library);
        web.pick(at(&web, &Thing::Folder(cwd)), &library);
        let inside = web.picked.as_ref().unwrap().inside.clone();
        fs::remove_dir_all(&dir).unwrap();
        assert_eq!(inside, ["sub/", "a.txt"]);
    }
}
