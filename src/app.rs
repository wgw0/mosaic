//! The window: folder tree on the left, treemap and lists on the right.

use crate::cleanup::Cleanup;
use crate::scan::{self, Node, Progress};
use crate::security::Security;
use crate::selection::{At, Selection};
use crate::{system, threats, titlebar, treemap};
use eframe::egui::{
    self, pos2, vec2, Align2, Color32, FontId, Rect, RichText, Rounding, Sense, Stroke, Ui,
};
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering::Relaxed;
use std::sync::{mpsc, Arc};
use std::time::{Duration, Instant};

const ROW: f32 = 24.0;
const LIMIT: usize = 500;
const TYPES: [(&str, Color32); 11] = [
    ("Programs", Color32::from_rgb(46, 125, 209)),
    ("Video", Color32::from_rgb(201, 82, 72)),
    ("Images", Color32::from_rgb(200, 102, 160)),
    ("Audio", Color32::from_rgb(110, 178, 218)),
    ("Archives", Color32::from_rgb(124, 110, 204)),
    ("Documents", Color32::from_rgb(140, 170, 52)),
    ("Code", Color32::from_rgb(204, 160, 92)),
    ("Data", Color32::from_rgb(38, 158, 128)),
    ("Games", Color32::from_rgb(230, 126, 34)),
    ("System", Color32::from_rgb(156, 106, 82)),
    ("Other", Color32::from_rgb(96, 106, 118)),
];

fn kind(name: &Path) -> usize {
    let ext = name
        .extension()
        .map(|e| e.to_string_lossy().to_lowercase())
        .unwrap_or_default();
    match ext.as_str() {
        "exe" | "dll" | "msi" | "msix" | "appx" | "jar" | "lib" | "pyd" | "pdb" => 0,
        "mp4" | "mkv" | "mov" | "avi" | "webm" | "wmv" => 1,
        "jpg" | "jpeg" | "png" | "gif" | "webp" | "heic" | "raw" | "psd" | "bmp" => 2,
        "mp3" | "flac" | "wav" | "m4a" | "ogg" | "aac" => 3,
        "zip" | "7z" | "rar" | "gz" | "tar" | "iso" | "cab" | "vhdx" | "vsix" | "nupkg" => 4,
        "pdf" | "doc" | "docx" | "xls" | "xlsx" | "ppt" | "pptx" | "txt" | "md" | "mbox" => 5,
        "rs" | "cs" | "c" | "cpp" | "h" | "js" | "ts" | "py" | "java" | "html" | "css" => 6,
        "dat" | "db" | "sqlite" | "bin" | "json" | "jsonl" | "ldb" | "xml" | "log" => 7,
        // Game data packs: Unreal, Source, Unity, Arma, Riot and Minecraft among them.
        "pak" | "ucas" | "utoc" | "vpk" | "arc" | "pbo" | "client" | "tfc" | "gma" => 8,
        "upk" | "wad" | "ewem" | "wem" | "bnk" | "bundle" | "assets" | "mca" => 8,
        "forge" | "rpf" => 8,
        "sys" => 9,
        // Call of Duty splits its data into .vfs0, .vfs1 and so on.
        v if v.starts_with("vfs") => 8,
        _ => 10,
    }
}

pub fn human(bytes: u64) -> String {
    let units = ["B", "KB", "MB", "GB", "TB"];
    let (mut v, mut u) = (bytes as f64, 0);
    while v >= 1024.0 && u + 1 < units.len() {
        v /= 1024.0;
        u += 1;
    }
    if u == 0 || v >= 100.0 {
        format!("{v:.0} {}", units[u])
    } else {
        format!("{v:.1} {}", units[u])
    }
}

#[derive(PartialEq, Clone, Copy)]
enum Tab {
    Explore,
    Largest,
    Types,
    Cleanup,
    Security,
}

struct Running {
    progress: Arc<Progress>,
    done: mpsc::Receiver<Node>,
    path: PathBuf,
    since: Instant,
}

struct Loaded {
    path: PathBuf,
    root: Node,
    largest: Vec<At>,
    types: [(u64, u64); TYPES.len()],
    errors: u64,
    seconds: f32,
    space: Option<(u64, u64)>,
}

impl Loaded {
    fn index(&mut self) {
        let mut files: Vec<(u64, At)> = Vec::new();
        let mut types = [(0, 0); TYPES.len()];
        walk(&self.root, &mut Vec::new(), &mut |n, at| {
            if !n.dir {
                let t = &mut types[kind(Path::new(&n.name))];
                t.0 += n.size;
                t.1 += 1;
                files.push((n.size, at.clone()));
            }
        });
        files.sort_unstable_by(|a, b| b.0.cmp(&a.0));
        files.truncate(LIMIT);
        self.largest = files.into_iter().map(|f| f.1).collect();
        self.types = types;
        self.space = system::drive_space(&self.path);
    }
}

fn walk(node: &Node, at: &mut At, visit: &mut impl FnMut(&Node, &At)) {
    for (i, child) in node.children.iter().enumerate() {
        at.push(i);
        visit(child, at);
        walk(child, at, visit);
        at.pop();
    }
}

pub struct App {
    input: String,
    running: Option<Running>,
    loaded: Option<Loaded>,
    tab: Tab,
    zoom: At,
    selection: Selection,
    /// A row the tree should scroll to on its next frame.
    reveal: Option<At>,
    open: HashSet<At>,
    query: String,
    found: Vec<At>,
    confirm: Option<At>,
    message: String,
    cleanup: Cleanup,
    security: Security,
}

impl App {
    pub fn new(cc: &eframe::CreationContext<'_>, start: Option<PathBuf>) -> Self {
        // Dark even when Windows is set to light.
        cc.egui_ctx.set_theme(egui::ThemePreference::Dark);
        let mut visuals = egui::Visuals::dark();
        visuals.panel_fill = Color32::from_rgb(17, 22, 29);
        visuals.window_fill = Color32::from_rgb(26, 33, 42);
        visuals.extreme_bg_color = Color32::from_rgb(10, 14, 20);
        visuals.selection.bg_fill = Color32::from_rgb(42, 98, 150);
        cc.egui_ctx.set_visuals(visuals);

        let mut app = App {
            input: std::env::var("SystemDrive").map_or("C:\\".into(), |d| d + "\\"),
            running: None,
            loaded: None,
            tab: Tab::Explore,
            zoom: Vec::new(),
            selection: Selection::default(),
            reveal: None,
            open: HashSet::new(),
            query: String::new(),
            found: Vec::new(),
            confirm: None,
            message: "Choose a drive or type a folder, then press Scan.".into(),
            cleanup: Cleanup::default(),
            security: Security::default(),
        };
        if start.as_deref() == Some(Path::new("--cleanup")) {
            app.tab = Tab::Cleanup;
        } else if start.as_deref() == Some(Path::new("--security")) {
            app.tab = Tab::Security;
        } else if let Some(path) = start {
            app.input = path.display().to_string();
            app.start(cc.egui_ctx.clone());
        }
        app
    }

    fn start(&mut self, ctx: egui::Context) {
        let path = PathBuf::from(self.input.trim());
        if !path.is_absolute() || !path.is_dir() {
            self.message = "Type a full folder path, such as C:\\Users.".into();
            return;
        }
        let progress = Arc::new(Progress::default());
        let (send, done) = mpsc::channel();
        let (p, from) = (progress.clone(), path.clone());
        std::thread::spawn(move || {
            let name = from.as_os_str().to_owned();
            let root = rayon::scope(|_| scan::scan(&from, name, &p));
            let _ = send.send(root);
            ctx.request_repaint();
        });
        self.running = Some(Running {
            progress,
            done,
            path,
            since: Instant::now(),
        });
    }

    fn poll(&mut self) {
        let Some(run) = &self.running else { return };
        let Ok(root) = run.done.try_recv() else {
            return;
        };
        let run = self.running.take().unwrap();
        if run.progress.cancel.load(Relaxed) {
            self.message = "Scan cancelled.".into();
            return;
        }
        let mut loaded = Loaded {
            path: run.path,
            root,
            largest: Vec::new(),
            types: [(0, 0); TYPES.len()],
            errors: run.progress.errors.load(Relaxed),
            seconds: run.since.elapsed().as_secs_f32(),
            space: None,
        };
        loaded.index();
        self.loaded = Some(loaded);
        self.message.clear();
        self.reset_view();
    }

    /// Indices shift after a scan or delete, so forget anything that holds them.
    fn reset_view(&mut self) {
        self.zoom.clear();
        self.selection = Selection::default();
        self.confirm = None;
        self.open = HashSet::from([Vec::new()]);
        self.search();
    }

    fn search(&mut self) {
        self.found.clear();
        let needle = self.query.trim().to_lowercase();
        let Some(l) = &self.loaded else { return };
        if needle.is_empty() {
            return;
        }
        let mut hits: Vec<(u64, At)> = Vec::new();
        walk(&l.root, &mut Vec::new(), &mut |n, at| {
            if n.name.to_string_lossy().to_lowercase().contains(&needle) {
                hits.push((n.size, at.clone()));
            }
        });
        hits.sort_unstable_by(|a, b| b.0.cmp(&a.0));
        hits.truncate(LIMIT);
        self.found = hits.into_iter().map(|h| h.1).collect();
    }

    /// A click on the treemap: selects, and reveals it in the tree.
    fn select(&mut self, at: At, ctrl: bool) {
        for n in 0..at.len() {
            self.open.insert(at[..n].to_vec());
        }
        self.selection.click(&[], &at, ctrl, false);
        // Search results may not include it, so go back to the tree.
        self.query.clear();
        self.found.clear();
        self.reveal = Some(at);
    }

    fn delete(&mut self, at: At) {
        let Some(l) = &mut self.loaded else { return };
        let path = l.root.path(&l.path, &at);
        if let Some(why) = system::protected(&path) {
            self.message = why.into();
            return;
        }
        let result = system::recycle(&path);
        // Only forget it once it has really gone.
        if path.symlink_metadata().is_err() {
            l.root.remove(&at);
            l.index();
            self.message = format!("Deleted {}", path.display());
            self.reset_view();
        } else if let Err(e) = result {
            self.message = e;
        }
    }

    fn tabs(&mut self, ui: &mut Ui) {
        ui.label(RichText::new("Mosaic").strong().size(17.0));
        ui.separator();
        for (tab, label) in [
            (Tab::Explore, "Explore"),
            (Tab::Largest, "Largest files"),
            (Tab::Types, "File types"),
            (Tab::Cleanup, "Cleanup"),
            (Tab::Security, "Security"),
        ] {
            ui.selectable_value(&mut self.tab, tab, label);
        }
    }

    fn top_bar(&mut self, ui: &mut Ui) {
        ui.horizontal(|ui| {
            if let Some(run) = &self.running {
                if ui.button("Cancel").clicked() {
                    run.progress.cancel.store(true, Relaxed);
                }
                ui.spinner();
                ui.label(format!(
                    "{} files, {}",
                    run.progress.files.load(Relaxed),
                    human(run.progress.bytes.load(Relaxed))
                ));
                return;
            }
            for letter in 'A'..='Z' {
                let drive = format!("{letter}:\\");
                // A and B are skipped: probing an empty floppy drive can stall.
                if letter > 'B' && Path::new(&drive).exists() {
                    if ui.button(format!("{letter}:")).clicked() {
                        self.input = drive;
                        self.start(ui.ctx().clone());
                    }
                }
            }
            let field = ui.add(egui::TextEdit::singleline(&mut self.input).desired_width(320.0));
            let entered = field.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
            if ui.button("Scan").clicked() || entered {
                self.start(ui.ctx().clone());
            }
        });
    }

    fn bottom_bar(&mut self, ui: &mut Ui) {
        let selected = self.selection.single().cloned();
        let mut scan = None;
        ui.horizontal(|ui| {
            let Some(l) = &self.loaded else { return };
            if let Some((used, total)) = l.space {
                let bar = egui::ProgressBar::new(used as f32 / total.max(1) as f32)
                    .desired_width(220.0)
                    .text(format!("{} used of {}", human(used), human(total)));
                ui.add(bar);
            }
            ui.label(format!(
                "{} in {} files, scanned in {:.1} s, {} unreadable",
                human(l.root.size),
                l.root.files,
                l.seconds,
                l.errors
            ));
        });
        let mut clear = false;
        ui.horizontal(|ui| {
            let count = self.selection.picked.len();
            if let (Some(l), true) = (&self.loaded, count > 1) {
                let (bytes, files) = self.selection.total(&l.root);
                ui.label(
                    RichText::new(format!(
                        "{count} selected: {} in {files} files",
                        human(bytes)
                    ))
                    .strong(),
                );
                clear = ui.button("Clear").clicked();
            }
            if let (Some(l), Some(at)) = (&self.loaded, &selected) {
                if let Some(node) = l.root.get(at) {
                    let path = l.root.path(&l.path, at);
                    let blocked = system::protected(&path);
                    let button = egui::Button::new("Move to Recycle Bin");
                    let response = ui.add_enabled(blocked.is_none() && !at.is_empty(), button);
                    if let Some(why) = blocked {
                        response.on_disabled_hover_text(why);
                    } else if response.clicked() {
                        self.confirm = Some(at.clone());
                    }
                    let idle = !self.security.busy();
                    if ui
                        .add_enabled(idle, egui::Button::new("Scan with Defender"))
                        .clicked()
                    {
                        scan = Some(path.clone());
                    }
                    let warning = (!node.dir)
                        .then(|| threats::disguised(&node.name.to_string_lossy()))
                        .flatten();
                    if let Some(warning) = warning {
                        ui.label(RichText::new(warning).color(Color32::from_rgb(230, 180, 80)));
                    }
                    ui.label(format!("{}  ({})", path.display(), human(node.size)));
                }
            }
        });
        if clear {
            self.selection = Selection::default();
        }
        if !self.message.is_empty() {
            ui.label(&self.message);
        }
        if let Some(path) = scan {
            self.security.scan(&path, ui.ctx().clone());
        }
        self.security.status(ui);
    }

    fn confirm_window(&mut self, ctx: &egui::Context) {
        let Some(at) = self.confirm.clone() else {
            return;
        };
        let Some(l) = &self.loaded else { return };
        let Some(node) = l.root.get(&at) else { return };
        let text = format!(
            "{}\n\n{} in {} file(s)",
            l.root.path(&l.path, &at).display(),
            human(node.size),
            node.files
        );
        let (mut yes, mut no) = (false, false);
        egui::Window::new("Move to Recycle Bin?")
            .collapsible(false)
            .resizable(false)
            .anchor(Align2::CENTER_CENTER, vec2(0.0, 0.0))
            .show(ctx, |ui| {
                ui.label(text);
                ui.horizontal(|ui| {
                    no = ui.button("Cancel").clicked();
                    yes = ui.button("Move to Recycle Bin").clicked();
                });
            });
        if yes {
            self.confirm = None;
            self.delete(at);
        } else if no {
            self.confirm = None;
        }
    }

    fn tree(&mut self, ui: &mut Ui) {
        if ui
            .add(
                egui::TextEdit::singleline(&mut self.query)
                    .hint_text("Search names")
                    .desired_width(f32::INFINITY),
            )
            .changed()
        {
            self.search();
        }
        let reveal = self.reveal.take();
        let Some(l) = &self.loaded else { return };
        let searching = !self.query.trim().is_empty();
        let rows = if searching {
            self.found.clone()
        } else {
            let mut rows = Vec::new();
            visible(&l.root, &mut Vec::new(), &self.open, &mut rows);
            rows
        };
        header(ui, if searching { "Matches" } else { "Name" });
        let toggle = list(
            ui,
            "tree",
            l,
            &rows,
            !searching,
            &self.open,
            &mut self.selection,
            reveal.as_ref(),
        );
        if let Some(at) = toggle {
            if self.open.remove(&at) {
                self.selection.close(&at);
            } else {
                self.open.insert(at);
            }
        }
    }

    fn map(&mut self, ui: &mut Ui) {
        let Some(l) = &self.loaded else { return };
        let Some(node) = l.root.get(&self.zoom) else {
            return;
        };
        let mut up = false;
        ui.horizontal(|ui| {
            up = ui
                .add_enabled(!self.zoom.is_empty(), egui::Button::new("Up"))
                .clicked();
            ui.label(l.root.path(&l.path, &self.zoom).display().to_string());
            ui.label(human(node.size));
        });
        ui.horizontal_wrapped(|ui| {
            for (name, color) in TYPES {
                ui.label(RichText::new("■").color(color));
                ui.label(name);
            }
        });

        ui.horizontal(|ui| {
            let one = self.selection.single();
            match one.and_then(|at| Some((at, l.root.get(at)?))) {
                Some((at, n)) => {
                    let path = l.root.path(&l.path, at).display().to_string();
                    if ui.button("Copy path").clicked() {
                        ui.ctx().copy_text(path.clone());
                    }
                    let text = format!("{}  {path}", human(n.size));
                    ui.add(egui::Label::new(RichText::new(text).strong()).truncate());
                }
                None => {
                    ui.add_enabled(false, egui::Button::new("Copy path"));
                    ui.label(RichText::new("Click a block to see where it is.").weak());
                }
            }
        });

        let (area, response) = ui.allocate_exact_size(ui.available_size(), Sense::click());
        let pointer = response.hover_pos();
        let mut hit = None;
        draw(
            &ui.painter_at(area),
            node,
            area,
            &mut self.zoom.clone(),
            0,
            pointer,
            &mut hit,
        );

        if let Some((at, rect)) = hit {
            ui.painter_at(area).rect_stroke(
                rect,
                Rounding::ZERO,
                Stroke::new(2.0_f32, Color32::WHITE),
            );
            if let Some(n) = l.root.get(&at) {
                let tip = format!("{}\n{}", l.root.path(&l.path, &at).display(), human(n.size));
                let response = response.on_hover_text_at_pointer(tip);
                if response.double_clicked() {
                    // Zoom one level towards what was clicked.
                    let next = at[..(self.zoom.len() + 1).min(at.len())].to_vec();
                    if l.root.get(&next).is_some_and(|n| n.dir) {
                        self.zoom = next;
                    }
                } else if response.clicked() {
                    let ctrl = response.ctx.input(|i| i.modifiers.command);
                    self.select(at, ctrl);
                    // The tree is drawn first, so it needs one more frame.
                    response.ctx.request_repaint();
                }
            }
        }
        if up {
            self.zoom.pop();
        }
    }

    fn largest(&mut self, ui: &mut Ui) {
        let Some(l) = &self.loaded else { return };
        ui.label(format!("The {} largest files", l.largest.len()));
        list(
            ui,
            "largest",
            l,
            &l.largest,
            false,
            &self.open,
            &mut self.selection,
            None,
        );
    }

    fn types(&mut self, ui: &mut Ui) {
        let Some(l) = &self.loaded else { return };
        let mut order: Vec<usize> = (0..TYPES.len()).collect();
        order.sort_by_key(|&i| std::cmp::Reverse(l.types[i].0));
        egui::Grid::new("types")
            .num_columns(4)
            .spacing([24.0, 10.0])
            .show(ui, |ui| {
                for i in order {
                    let (bytes, files) = l.types[i];
                    let share = bytes as f32 / l.root.size.max(1) as f32;
                    ui.label(RichText::new(TYPES[i].0).color(TYPES[i].1).strong());
                    ui.label(human(bytes));
                    ui.label(format!("{files} files"));
                    ui.add(
                        egui::ProgressBar::new(share)
                            .desired_width(300.0)
                            .fill(TYPES[i].1),
                    );
                    ui.end_row();
                }
            });
    }
}

fn visible(node: &Node, at: &mut At, open: &HashSet<At>, out: &mut Vec<At>) {
    out.push(at.clone());
    if open.contains(at) {
        for (i, child) in node.children.iter().enumerate() {
            at.push(i);
            visible(child, at, open, out);
            at.pop();
        }
    }
}

/// Column titles lined up with the rows of `list`.
fn header(ui: &mut Ui, name: &str) {
    let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), ROW), Sense::hover());
    let font = FontId::proportional(13.0);
    let color = ui.visuals().weak_text_color();
    for (x, align, text) in [
        (r.left() + 6.0, Align2::LEFT_CENTER, name),
        (r.right() - 72.0, Align2::RIGHT_CENTER, "Size"),
        (r.right() - 8.0, Align2::RIGHT_CENTER, "Share"),
    ] {
        ui.painter()
            .text(pos2(x, r.center().y), align, text, font.clone(), color);
    }
    ui.painter().hline(
        r.x_range(),
        r.bottom(),
        Stroke::new(1.0_f32, Color32::from_gray(50)),
    );
}

/// Draws only the rows on screen and handles selecting them.
/// Returns a folder to open or close.
fn list(
    ui: &mut Ui,
    id: &str,
    l: &Loaded,
    rows: &[At],
    as_tree: bool,
    open: &HashSet<At>,
    selection: &mut Selection,
    reveal: Option<&At>,
) -> Option<At> {
    let mut toggle = None;
    let (ctrl, shift, down, pointer) = ui.input(|i| {
        (
            i.modifiers.command,
            i.modifiers.shift,
            i.pointer.primary_down(),
            i.pointer.interact_pos(),
        )
    });
    if !down {
        selection.dragging = false;
    }
    let mut scroll = egui::ScrollArea::vertical()
        .id_salt(id)
        .auto_shrink(false)
        // Dragging selects here, so it must not scroll.
        .drag_to_scroll(false);
    if let Some(i) = reveal.and_then(|at| rows.iter().position(|r| r == at)) {
        // Puts the row in the middle of the list.
        let top = i as f32 * (ROW + ui.spacing().item_spacing.y);
        scroll = scroll.vertical_scroll_offset((top - ui.available_height() / 2.0).max(0.0));
    }
    scroll.show_rows(ui, ROW, rows.len(), |ui, range| {
        // Dragging past the top or bottom scrolls the list.
        if let (true, Some(p)) = (selection.dragging, pointer) {
            let view = ui.clip_rect();
            let past = (view.top() + ROW - p.y).max(0.0) - (p.y - view.bottom() + ROW).max(0.0);
            if past != 0.0 {
                ui.scroll_with_delta(vec2(0.0, past.clamp(-ROW, ROW) * 0.5));
                ui.ctx().request_repaint();
            }
        }
        for at in &rows[range] {
            let Some(node) = l.root.get(at) else { continue };
            let parent = &at[..at.len().saturating_sub(1)];
            let total = l.root.get(parent).map_or(1, |p| p.size).max(1);
            let share = if at.is_empty() {
                1.0
            } else {
                node.size as f32 / total as f32
            };

            let (r, response) =
                ui.allocate_exact_size(vec2(ui.available_width(), ROW), Sense::click_and_drag());
            if response.drag_started_by(egui::PointerButton::Primary) {
                selection.start_drag(at, ctrl);
            }
            // Rows are matched by height, so the drag may stray sideways.
            if selection.dragging && pointer.is_some_and(|p| r.y_range().contains(p.y)) {
                selection.drag_to(rows, at);
            }
            let painter = ui.painter_at(r);
            if selection.picked.contains(at) {
                painter.rect_filled(r, Rounding::ZERO, ui.visuals().selection.bg_fill);
            }
            let bar = Rect::from_min_size(r.min, vec2(r.width() * 0.5 * share, r.height()));
            let tint = if node.dir {
                Color32::from_rgba_unmultiplied(46, 125, 209, 60)
            } else {
                let c = TYPES[kind(Path::new(&node.name))].1;
                Color32::from_rgba_unmultiplied(c.r(), c.g(), c.b(), 60)
            };
            painter.rect_filled(bar, Rounding::ZERO, tint);

            let indent = if as_tree { at.len() as f32 * 16.0 } else { 0.0 };
            let mark = match (as_tree && node.dir, open.contains(at)) {
                (true, true) => "⏷ ",
                (true, false) => "⏵ ",
                _ => "   ",
            };
            let name = if as_tree {
                node.name.to_string_lossy().into_owned()
            } else {
                l.root.path(&l.path, at).display().to_string()
            };
            let text = ui.visuals().text_color();
            let font = FontId::proportional(14.0);
            let clip = Rect::from_min_max(r.min, pos2(r.right() - 150.0, r.bottom()));
            painter
                .with_clip_rect(clip.intersect(painter.clip_rect()))
                .text(
                    pos2(r.left() + indent + 6.0, r.center().y),
                    Align2::LEFT_CENTER,
                    format!("{mark}{name}"),
                    font.clone(),
                    text,
                );
            painter.text(
                pos2(r.right() - 72.0, r.center().y),
                Align2::RIGHT_CENTER,
                human(node.size),
                font.clone(),
                text,
            );
            painter.text(
                pos2(r.right() - 8.0, r.center().y),
                Align2::RIGHT_CENTER,
                format!("{:.1}%", share * 100.0),
                font,
                text,
            );

            if response.clicked() {
                let on_mark = response
                    .interact_pointer_pos()
                    .is_some_and(|p| p.x < r.left() + indent + 24.0);
                if as_tree && node.dir && on_mark {
                    toggle = Some(at.clone());
                } else {
                    selection.click(rows, at, ctrl, shift);
                }
            }
            if as_tree && node.dir && response.double_clicked() && !ctrl && !shift {
                toggle = Some(at.clone());
            }
        }
    });
    toggle
}

/// Draws the children of `node` into `area`, recursing while there is room.
fn draw(
    painter: &egui::Painter,
    node: &Node,
    area: Rect,
    at: &mut At,
    depth: usize,
    pointer: Option<egui::Pos2>,
    hit: &mut Option<(At, Rect)>,
) {
    // Too-small items are left as background, which keeps each frame cheap.
    let smallest = 9.0 * node.size.max(1) as f64 / (area.area() as f64).max(1.0);
    let sizes: Vec<u64> = node
        .children
        .iter()
        .map(|c| c.size)
        .take_while(|&s| s as f64 >= smallest)
        .collect();
    let shown: u64 = sizes.iter().sum();
    let mut all = sizes.clone();
    all.push(node.size.saturating_sub(shown));
    let rects = treemap::layout(&all, area);

    for (i, (child, rect)) in node
        .children
        .iter()
        .zip(rects)
        .take(sizes.len())
        .enumerate()
    {
        at.push(i);
        if pointer.is_some_and(|p| rect.contains(p)) {
            *hit = Some((at.clone(), rect));
        }
        let inner = rect.shrink(1.0);
        if inner.is_positive() {
            let titled = inner.width() > 60.0 && inner.height() > 34.0 && depth < 3;
            if child.dir {
                let shade = 30 + (depth as u8).min(6) * 7;
                painter.rect_filled(inner, Rounding::ZERO, Color32::from_gray(shade));
                let mut body = inner.shrink(2.0);
                if titled {
                    label(painter, inner, child);
                    body.min.y += 16.0;
                }
                if body.width() > 4.0 && body.height() > 4.0 {
                    draw(painter, child, body, at, depth + 1, pointer, hit);
                }
            } else {
                let color = TYPES[kind(Path::new(&child.name))].1;
                painter.rect_filled(inner, Rounding::ZERO, color);
                if inner.width() > 70.0 && inner.height() > 34.0 {
                    label(painter, inner, child);
                }
            }
        }
        at.pop();
    }
}

fn label(painter: &egui::Painter, rect: Rect, node: &Node) {
    painter
        .with_clip_rect(rect.intersect(painter.clip_rect()))
        .text(
            rect.min + vec2(4.0, 2.0),
            Align2::LEFT_TOP,
            format!("{}  {}", node.name.to_string_lossy(), human(node.size)),
            FontId::proportional(12.0),
            Color32::WHITE,
        );
}

impl eframe::App for App {
    fn update(&mut self, ctx: &egui::Context, _: &mut eframe::Frame) {
        self.poll();
        self.security.poll(ctx);
        if self.running.is_some() {
            ctx.request_repaint_after(Duration::from_millis(100));
        }
        titlebar::show(ctx, |ui| self.tabs(ui));
        // Drive and folder controls mean nothing on the Cleanup screen.
        if !matches!(self.tab, Tab::Cleanup | Tab::Security) {
            egui::TopBottomPanel::top("top").show(ctx, |ui| self.top_bar(ui));
        }
        egui::TopBottomPanel::bottom("bottom").show(ctx, |ui| {
            match self.tab {
                Tab::Cleanup => self.cleanup.footer(ui),
                // Its results show on the screen itself.
                Tab::Security => {}
                _ => self.bottom_bar(ui),
            }
        });
        // No browsing or deleting while a new scan runs or a delete is waiting.
        let busy = self.confirm.is_some();
        if self.tab == Tab::Explore && self.loaded.is_some() {
            egui::SidePanel::left("tree")
                .default_width(460.0)
                .show(ctx, |ui| {
                    ui.add_enabled_ui(!busy, |ui| self.tree(ui));
                });
        }
        egui::CentralPanel::default().show(ctx, |ui| {
            ui.add_enabled_ui(!busy, |ui| match self.tab {
                Tab::Explore => self.map(ui),
                Tab::Largest => self.largest(ui),
                Tab::Types => self.types(ui),
                Tab::Cleanup => self.cleanup.show(ui),
                Tab::Security => self.security.show(ui),
            });
        });
        self.confirm_window(ctx);
        self.cleanup.windows(ctx);
        titlebar::resize_edges(ctx);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::{pos2, Event, Modifiers, PointerButton, RawInput};

    #[test]
    fn names_the_kind_of_common_files() {
        let of = |n: &str| TYPES[kind(Path::new(n))].0;
        assert_eq!(of("pakchunk10-Windows.ucas"), "Games");
        assert_eq!(of("data.VFS3"), "Games");
        assert_eq!(of("pagefile.sys"), "System");
        assert_eq!(of("app.jar"), "Programs");
        assert_eq!(of("mystery"), "Other");
    }

    #[test]
    fn revealing_scrolls_to_a_far_row() {
        let children = (0..200)
            .map(|i| Node {
                name: i.to_string().into(),
                size: 1,
                files: 1,
                dir: false,
                children: Vec::new(),
            })
            .collect();
        let l = Loaded {
            path: "C:\\x".into(),
            root: Node {
                name: "x".into(),
                size: 200,
                files: 200,
                dir: true,
                children,
            },
            largest: Vec::new(),
            types: [(0, 0); TYPES.len()],
            errors: 0,
            seconds: 0.0,
            space: None,
        };
        let rows: Vec<At> = (0..200).map(|i| vec![i]).collect();
        let ctx = egui::Context::default();
        let mut selection = Selection::default();
        let mut time = 0.0;
        let mut frame = |selection: &mut Selection, events: Vec<Event>, reveal: Option<&At>| {
            time += 0.5;
            let input = RawInput {
                screen_rect: Some(Rect::from_min_size(pos2(0.0, 0.0), vec2(600.0, 400.0))),
                time: Some(time),
                events,
                ..Default::default()
            };
            let _ = ctx.run(input, |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    list(
                        ui,
                        "t",
                        &l,
                        &rows,
                        false,
                        &HashSet::new(),
                        selection,
                        reveal,
                    );
                });
            });
        };
        frame(&mut selection, vec![], None);
        frame(&mut selection, vec![], Some(&rows[150]));
        frame(&mut selection, vec![], None);
        // Clicking the middle of the list should now hit row 150 or a neighbour.
        let middle = pos2(200.0, 200.0);
        for pressed in [true, false] {
            let click = Event::PointerButton {
                pos: middle,
                button: PointerButton::Primary,
                pressed,
                modifiers: Modifiers::NONE,
            };
            frame(
                &mut selection,
                vec![Event::PointerMoved(middle), click],
                None,
            );
        }
        let row = selection.single().expect("a row is there")[0];
        assert!((148..=152).contains(&row), "landed on {row}");
    }

    /// Feeds real mouse events through the list, as the window would.
    #[test]
    fn dragging_and_ctrl_clicking_rows() {
        let file = |n: &str| Node {
            name: n.into(),
            size: 10,
            files: 1,
            dir: false,
            children: Vec::new(),
        };
        let l = Loaded {
            path: "C:\\x".into(),
            root: Node {
                name: "x".into(),
                size: 50,
                files: 5,
                dir: true,
                children: ["a", "b", "c", "d", "e"].map(file).into(),
            },
            largest: Vec::new(),
            types: [(0, 0); TYPES.len()],
            errors: 0,
            seconds: 0.0,
            space: None,
        };
        let rows: Vec<At> = (0..5).map(|i| vec![i]).collect();
        let ctx = egui::Context::default();
        let mut selection = Selection::default();
        let mut time = 0.0;
        let mut frame = |selection: &mut Selection, events: Vec<Event>, modifiers: Modifiers| {
            time += 0.5;
            let input = RawInput {
                screen_rect: Some(Rect::from_min_size(pos2(0.0, 0.0), vec2(600.0, 400.0))),
                time: Some(time),
                modifiers,
                events,
                ..Default::default()
            };
            let _ = ctx.run(input, |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    list(ui, "t", &l, &rows, false, &HashSet::new(), selection, None);
                });
            });
        };
        // Middle of row `i`: panel margin, half a row, then row plus spacing.
        let row = |i: usize| pos2(200.0, 8.0 + ROW / 2.0 + i as f32 * (ROW + 3.0));
        let button = |i, pressed, modifiers| Event::PointerButton {
            pos: row(i),
            button: PointerButton::Primary,
            pressed,
            modifiers,
        };
        let none = Modifiers::NONE;
        let picked = |s: &Selection| s.picked.iter().map(|a| a[0]).collect::<Vec<_>>();
        frame(&mut selection, vec![], none);

        frame(
            &mut selection,
            vec![Event::PointerMoved(row(1)), button(1, true, none)],
            none,
        );
        for i in [2, 3, 2, 3] {
            frame(&mut selection, vec![Event::PointerMoved(row(i))], none);
        }
        frame(&mut selection, vec![button(3, false, none)], none);
        frame(&mut selection, vec![], none);
        assert_eq!(picked(&selection), [1, 2, 3]);

        let ctrl = Modifiers::COMMAND;
        for i in [0, 2] {
            frame(
                &mut selection,
                vec![Event::PointerMoved(row(i)), button(i, true, ctrl)],
                ctrl,
            );
            frame(&mut selection, vec![button(i, false, ctrl)], ctrl);
        }
        assert_eq!(picked(&selection), [0, 1, 3]);
        assert_eq!(selection.total(&l.root).0, 30);

        frame(
            &mut selection,
            vec![Event::PointerMoved(row(4)), button(4, true, none)],
            none,
        );
        frame(&mut selection, vec![button(4, false, none)], none);
        assert_eq!(picked(&selection), [4]);
    }
}
