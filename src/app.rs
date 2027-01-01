//! The window: folder tree on the left, treemap and lists on the right.

use crate::cleanup::Cleanup;
use crate::kinds::{human, TYPES};
use crate::list::{header, visible, Action, List};
use crate::loaded::{Loaded, Search};
use crate::recycling::{self, Outcome, Recycler};
use crate::scan::{self, Node, Progress};
use crate::security::Security;
use crate::selection::{At, Selection};
use crate::task::Task;
use crate::{map, system, threats, titlebar};
use eframe::egui::{
    self, vec2, Align2, Color32, CornerRadius, Key, RichText, Role, Sense, Stroke, StrokeKind, Ui,
    ViewportCommand, WidgetInfo,
};
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering::Relaxed;
use std::sync::Arc;
use std::task::Poll;
use std::time::{Duration, Instant};

const AMBER: Color32 = Color32::from_rgb(230, 180, 80);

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
    task: Task<Loaded>,
    since: Instant,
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
    searching: Option<Search>,
    found: Vec<At>,
    /// Items waiting for a yes or no before they go to the Recycle Bin.
    confirm: Option<Vec<At>>,
    recycling: Option<Task<Outcome>>,
    recycler: Recycler,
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

        let mut app = App::idle(system::recycle);
        if start.as_deref() == Some(Path::new("--cleanup")) {
            app.tab = Tab::Cleanup;
        } else if start.as_deref() == Some(Path::new("--security")) {
            app.tab = Tab::Security;
        } else if let Some(path) = start {
            app.input = path.display().to_string();
            app.start(&cc.egui_ctx);
        }
        app
    }

    /// Nothing scanned yet.
    fn idle(recycler: Recycler) -> App {
        App {
            input: std::env::var("SystemDrive").map_or("C:\\".into(), |d| d + "\\"),
            running: None,
            loaded: None,
            tab: Tab::Explore,
            zoom: Vec::new(),
            selection: Selection::default(),
            reveal: None,
            open: HashSet::new(),
            query: String::new(),
            searching: None,
            found: Vec::new(),
            confirm: None,
            recycling: None,
            recycler,
            message: "Choose a drive or type a folder, then press Scan.".into(),
            cleanup: Cleanup::default(),
            security: Security::default(),
        }
    }

    fn start(&mut self, ctx: &egui::Context) {
        // A recycling result is for the tree on screen, so that has to stay.
        if self.recycling.is_some() {
            return;
        }
        let typed = Path::new(self.input.trim());
        // Tidies slashes and "..", so every path made from this one is plain.
        let path = match std::path::absolute(typed) {
            Ok(path) if typed.is_absolute() && path.is_dir() => path,
            _ => {
                self.message = "Type a full folder path, such as C:\\Users.".into();
                return;
            }
        };
        let progress = Arc::new(Progress::default());
        let shared = progress.clone();
        let task = Task::start(ctx, move || {
            let name = path.as_os_str().to_owned();
            let root = rayon::scope(|_| scan::scan(&path, name, &shared));
            Loaded::new(path, root, shared.errors.load(Relaxed))
        });
        self.confirm = None;
        self.running = Some(Running {
            progress,
            task,
            since: Instant::now(),
        });
    }

    /// Picks up finished background work.
    fn poll(&mut self, ctx: &egui::Context) {
        if let Some(found) = self.searching.as_mut().and_then(Search::poll) {
            self.found = found;
            self.searching = None;
        }
        if let Some(Poll::Ready(outcome)) = self.recycling.as_ref().map(Task::poll) {
            self.recycling = None;
            self.recycled(ctx, outcome);
        }
        let Some(run) = &self.running else { return };
        let Poll::Ready(loaded) = run.task.poll() else {
            return;
        };
        let cancelled = run.progress.cancel.load(Relaxed);
        let seconds = run.since.elapsed().as_secs_f32();
        self.running = None;
        match loaded {
            _ if cancelled => self.message = "Scan cancelled.".into(),
            None => self.message = "The scan stopped because of a fault in Mosaic.".into(),
            Some(loaded) => {
                self.searching = None;
                let old = self.loaded.replace(Loaded { seconds, ..loaded });
                // Freeing a big tree takes long enough to notice.
                std::thread::spawn(move || drop(old));
                self.message.clear();
                self.reset_view(ctx);
            }
        }
    }

    /// Positions shift after a scan or delete, so forget anything that holds them.
    fn reset_view(&mut self, ctx: &egui::Context) {
        self.zoom.clear();
        self.selection = Selection::default();
        self.reveal = None;
        self.confirm = None;
        self.open = HashSet::from([Vec::new()]);
        self.found.clear();
        self.search(ctx);
    }

    fn search(&mut self, ctx: &egui::Context) {
        // Stops the search for the text as it was.
        self.searching = None;
        match &self.loaded {
            Some(l) if !self.query.trim().is_empty() => {
                self.searching = Some(Search::start(ctx, &l.root, &self.query));
            }
            _ => self.found.clear(),
        }
    }

    /// A click on the treemap: selects, and reveals it in the tree.
    fn select(&mut self, at: At, ctrl: bool) {
        for n in 0..at.len() {
            self.open.insert(at[..n].to_vec());
        }
        self.selection.click(&[], &at, ctrl, false);
        // Search results may not include it, so go back to the tree.
        self.query.clear();
        self.searching = None;
        self.found.clear();
        self.reveal = Some(at);
    }

    /// Nothing may be deleted while the tree is about to be replaced.
    fn can_delete(&self) -> bool {
        self.running.is_none() && self.recycling.is_none() && self.confirm.is_none()
    }

    /// The selected items with their paths, or why one of them has to stay.
    fn deletable(&self, items: &[At]) -> Result<Vec<(At, PathBuf)>, String> {
        let Some(l) = &self.loaded else {
            return Err("Nothing has been scanned.".into());
        };
        let check = |at: &At| {
            let path = l.path_of(at);
            let why = match at.is_empty() {
                true => Some("This is the folder that was scanned."),
                false => system::refusal(&path),
            };
            match why {
                Some(why) => Err(format!("{}: {why}", path.display())),
                None => Ok((at.clone(), path)),
            }
        };
        items.iter().map(check).collect()
    }

    fn ask_to_delete(&mut self) {
        let items: Vec<At> = self.selection.tops().into_iter().cloned().collect();
        if items.is_empty() || !self.can_delete() {
            return;
        }
        match self.deletable(&items) {
            Ok(_) => self.confirm = Some(items),
            Err(why) => self.message = why,
        }
    }

    fn delete(&mut self, ctx: &egui::Context, items: &[At]) {
        if !self.can_delete() {
            return;
        }
        // Checked again, as a folder can change while the question is open.
        match self.deletable(items) {
            Ok(items) => {
                let recycler = self.recycler;
                self.message.clear();
                self.recycling = Some(Task::start(ctx, move || recycling::run(items, recycler)));
            }
            Err(why) => self.message = why,
        }
    }

    fn recycled(&mut self, ctx: &egui::Context, outcome: Option<Outcome>) {
        let Some(outcome) = outcome else {
            self.message = "Deleting stopped because of a fault. Scan again to be sure.".into();
            return;
        };
        self.message = outcome.message;
        if !outcome.changes.is_empty() {
            self.searching = None;
            if let Some(l) = &mut self.loaded {
                l.apply(outcome.changes);
            }
            self.reset_view(ctx);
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
                if letter > 'B'
                    && Path::new(&drive).exists()
                    && ui.button(format!("{letter}:")).clicked()
                {
                    self.input = drive;
                    self.start(ui.ctx());
                }
            }
            let field = ui.add(egui::TextEdit::singleline(&mut self.input).desired_width(320.0));
            let entered = field.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
            if ui.button("Scan").clicked() || entered {
                self.start(ui.ctx());
            }
        });
    }

    fn bottom_bar(&mut self, ui: &mut Ui) {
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
        ui.horizontal(|ui| self.selection_bar(ui));
        if self.recycling.is_some() {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label("Moving to the Recycle Bin...");
            });
        }
        if !self.message.is_empty() {
            ui.label(&self.message);
        }
        self.security.status(ui);
    }

    /// What is selected, and what can be done with it.
    fn selection_bar(&mut self, ui: &mut Ui) {
        let Some(l) = &self.loaded else { return };
        let tops = self.selection.tops();
        if tops.is_empty() {
            return;
        }
        // A quick look at the first few. Everything is checked properly on a click.
        let blocked = tops.iter().take(100).find_map(|at| match at.is_empty() {
            true => Some("The folder that was scanned cannot be deleted."),
            false => system::protected(&l.path_of(at)),
        });
        let button = egui::Button::new("Move to Recycle Bin");
        let response = ui.add_enabled(blocked.is_none() && self.can_delete(), button);
        let delete = response.clicked();
        response.on_disabled_hover_text(blocked.unwrap_or("Wait for Mosaic to finish."));

        let (mut scan, mut clear) = (None, false);
        let single = self.selection.single();
        if let Some((at, node)) = single.and_then(|at| Some((at, l.root.get(at)?))) {
            let path = l.path_of(at);
            let idle = !self.security.busy();
            let defender = egui::Button::new("Scan with Defender");
            if ui.add_enabled(idle, defender).clicked() {
                scan = Some(path.clone());
            }
            if !node.dir {
                if let Some(warning) = threats::disguised(&node.name.to_string_lossy()) {
                    ui.label(RichText::new(warning).color(AMBER));
                }
            }
            ui.label(format!("{}  ({})", path.display(), human(node.size)));
        } else {
            clear = ui.button("Clear").clicked();
            let (bytes, files) = self.selection.total(&l.root);
            let count = self.selection.picked.len();
            let text = format!("{count} selected: {} in {files} files", human(bytes));
            ui.label(RichText::new(text).strong());
        }
        if let Some(path) = scan {
            self.security.scan(&path, ui.ctx());
        }
        if clear {
            self.selection = Selection::default();
        }
        if delete {
            self.ask_to_delete();
        }
    }

    fn confirm_window(&mut self, ctx: &egui::Context) {
        let (Some(items), Some(l)) = (&self.confirm, &self.loaded) else {
            return;
        };
        const SHOWN: usize = 8;
        let nodes: Vec<_> = items.iter().filter_map(|at| l.root.get(at)).collect();
        let bytes = nodes.iter().map(|n| n.size).sum();
        let files: u64 = nodes.iter().map(|n| n.files).sum();
        let (mut yes, mut no) = (false, false);
        egui::Window::new("Move to Recycle Bin?")
            .collapsible(false)
            .resizable(false)
            .anchor(Align2::CENTER_CENTER, vec2(0.0, 0.0))
            .show(ctx, |ui| {
                for at in items.iter().take(SHOWN) {
                    ui.label(l.path_of(at).display().to_string());
                }
                if items.len() > SHOWN {
                    ui.label(format!("and {} more", items.len() - SHOWN));
                }
                ui.add_space(8.0);
                ui.label(format!("{} in {files} file(s)", human(bytes)));
                ui.horizontal(|ui| {
                    no = ui.button("Cancel").clicked();
                    yes = ui.button("Recycle").clicked();
                });
            });
        no |= ctx.input(|i| i.key_pressed(Key::Escape));
        if yes || no {
            let items = self.confirm.take().unwrap_or_default();
            if yes {
                self.delete(ctx, &items);
            }
        }
    }

    fn tree(&mut self, ui: &mut Ui) {
        let hint = egui::TextEdit::singleline(&mut self.query)
            .hint_text("Search names")
            .desired_width(f32::INFINITY);
        if ui.add(hint).changed() {
            self.search(ui.ctx());
        }
        let reveal = self.reveal.take();
        let Some(l) = &self.loaded else { return };
        let matching = !self.query.trim().is_empty();
        let mut rows = Vec::new();
        if !matching {
            visible(&l.root, &mut Vec::new(), &self.open, &mut rows);
        }
        let title = match (matching, &self.searching) {
            (false, _) => "Name",
            (true, Some(_)) => "Searching...",
            (true, None) => "Matches",
        };
        header(ui, title);
        let list = List {
            id: "tree",
            loaded: l,
            rows: if matching { &self.found } else { &rows },
            open: (!matching).then_some(&self.open),
            reveal: reveal.as_ref(),
        };
        let action = list.show(ui, &mut self.selection);
        self.act(action);
    }

    fn act(&mut self, action: Option<Action>) {
        match action {
            Some(Action::Toggle(at)) => {
                if self.open.remove(&at) {
                    self.selection.close(&at);
                } else {
                    self.open.insert(at);
                }
            }
            Some(Action::Delete) => self.ask_to_delete(),
            None => {}
        }
    }

    fn map(&mut self, ui: &mut Ui) {
        let Some(l) = &self.loaded else { return };
        let Some(node) = l.root.get(&self.zoom) else {
            return;
        };
        let here = l.path_of(&self.zoom).display().to_string();
        let mut up = false;
        ui.horizontal(|ui| {
            let button = egui::Button::new("Up");
            up = ui.add_enabled(!self.zoom.is_empty(), button).clicked();
            ui.label(&here);
            ui.label(human(node.size));
        });
        ui.horizontal_wrapped(|ui| {
            for (name, color) in TYPES {
                let (r, _) = ui.allocate_exact_size(vec2(10.0, 10.0), Sense::hover());
                ui.painter().rect_filled(r, CornerRadius::ZERO, color);
                ui.label(name);
            }
        });

        ui.horizontal(|ui| {
            let one = self.selection.single();
            match one.and_then(|at| Some((at, l.root.get(at)?))) {
                Some((at, n)) => {
                    let path = l.path_of(at).display().to_string();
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
        response.widget_info(|| {
            let text = format!("Map of {here}. The list beside it has the same files.");
            WidgetInfo::labeled(Role::Image, ui.is_enabled(), text)
        });
        let painter = ui.painter_at(area);
        let hit = map::draw(&painter, node, &self.zoom, area, response.hover_pos());

        if up {
            self.zoom = zoom_out(&l.root, &self.zoom);
        }
        if let Some((at, rect)) = hit {
            let outline = Stroke::new(2.0_f32, Color32::WHITE);
            painter.rect_stroke(rect, CornerRadius::ZERO, outline, StrokeKind::Inside);
            if let Some(n) = l.root.get(&at) {
                let tip = format!("{}\n{}", l.path_of(&at).display(), human(n.size));
                let response = response.on_hover_text_at_pointer(tip);
                if response.double_clicked() {
                    self.zoom = zoom_in(&l.root, &self.zoom, &at);
                } else if response.clicked() {
                    let ctrl = ui.input(|i| i.modifiers.command);
                    self.select(at, ctrl);
                    // The tree is drawn first, so it needs one more frame.
                    ui.ctx().request_repaint();
                }
            }
        }
    }

    fn largest(&mut self, ui: &mut Ui) {
        let Some(l) = &self.loaded else { return };
        ui.label(format!("The {} largest files", l.largest.len()));
        let list = List {
            id: "largest",
            loaded: l,
            rows: &l.largest,
            open: None,
            reveal: None,
        };
        let action = list.show(ui, &mut self.selection);
        self.act(action);
    }

    fn types(&mut self, ui: &mut Ui) {
        let Some(l) = &self.loaded else { return };
        let mut order: Vec<usize> = (0..TYPES.len()).collect();
        order.sort_by_key(|&i| std::cmp::Reverse(l.types[i].0));
        let grid = egui::Grid::new("types").num_columns(4);
        grid.spacing([24.0, 10.0]).show(ui, |ui| {
            for i in order {
                let ((bytes, files), (name, color)) = (l.types[i], TYPES[i]);
                let share = bytes as f32 / l.root.size.max(1) as f32;
                ui.label(RichText::new(name).color(color).strong());
                ui.label(human(bytes));
                ui.label(format!("{files} files"));
                let bar = egui::ProgressBar::new(share).desired_width(300.0);
                ui.add(bar.fill(color));
                ui.end_row();
            }
        });
    }

    /// Keeps work moving, also while the window is minimised and not drawn.
    fn background(&mut self, ctx: &egui::Context) {
        self.poll(ctx);
        self.security.poll(ctx);
    }

    fn draw(&mut self, ui: &mut Ui) {
        let ctx = &ui.ctx().clone();
        if self.running.is_some() {
            ctx.request_repaint_after(Duration::from_millis(100));
        }
        // Closing now would stop Windows part of the way through.
        if self.recycling.is_some() && ctx.input(|i| i.viewport().close_requested()) {
            ctx.send_viewport_cmd(ViewportCommand::CancelClose);
            self.message = "Mosaic can close once this has finished.".into();
        }
        titlebar::show(ui, |ui| self.tabs(ui));

        // Nothing behind a question reacts, and the tree rests while items leave it.
        // During a scan the old results can be browsed, but not deleted from.
        let asking = self.confirm.is_some() || self.cleanup.asking();
        let busy = asking || self.recycling.is_some();
        // Drive and folder controls mean nothing on the Cleanup screen.
        if !matches!(self.tab, Tab::Cleanup | Tab::Security) {
            egui::Panel::top("top").show(ui, |ui| {
                ui.add_enabled_ui(!busy, |ui| self.top_bar(ui));
            });
        }
        egui::Panel::bottom("bottom").show(ui, |ui| {
            ui.add_enabled_ui(!asking, |ui| match self.tab {
                Tab::Cleanup => self.cleanup.footer(ui),
                // Its results show on the screen itself.
                Tab::Security => {}
                _ => self.bottom_bar(ui),
            });
        });
        if self.tab == Tab::Explore && self.loaded.is_some() {
            let panel = egui::Panel::left("tree").default_size(460.0);
            panel.show(ui, |ui| {
                ui.add_enabled_ui(!busy, |ui| self.tree(ui));
            });
        }
        egui::CentralPanel::default().show(ui, |ui| {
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

/// One step from `zoom` towards `at`, passing through folders the map shows as one.
fn zoom_in(root: &Node, zoom: &At, at: &At) -> At {
    let mut next = zoom.clone();
    while let Some(&i) = at.get(next.len()) {
        next.push(i);
        match root.get(&next) {
            Some(n) if n.dir && map::only_folder(n).is_some() => {}
            Some(n) if n.dir => return next,
            _ => {
                next.pop();
                break;
            }
        }
    }
    next
}

/// Back out to where `zoom_in` would have come from.
fn zoom_out(root: &Node, zoom: &At) -> At {
    let mut next = zoom.clone();
    while next.pop().is_some() {
        if root
            .get(&next)
            .is_some_and(|n| map::only_folder(n).is_none())
        {
            break;
        }
    }
    next
}

impl eframe::App for App {
    fn logic(&mut self, ctx: &egui::Context, _: &mut eframe::Frame) {
        self.background(ctx);
    }

    fn ui(&mut self, ui: &mut Ui, _: &mut eframe::Frame) {
        self.draw(ui);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::{Sandbox, Screen};
    use std::fs;

    const MB: usize = 1 << 20;

    /// Deletes for real, but only what the test made.
    fn stand_in(paths: &[PathBuf]) -> Result<(), String> {
        for p in paths {
            assert!(p.to_string_lossy().contains("mosaic-app-"), "{p:?}");
            match p.is_dir() {
                true => fs::remove_dir_all(p).unwrap(),
                false => fs::remove_file(p).unwrap(),
            }
        }
        Ok(())
    }

    /// What `eframe` does for each frame.
    fn show(app: &mut App, ui: &mut Ui) {
        app.background(&ui.ctx().clone());
        app.draw(ui);
    }

    fn wait(app: &mut App, screen: &mut Screen, label: &str) {
        screen.wait_for(label, |s| s.frame(|ui| show(app, ui)));
    }

    fn click(app: &mut App, screen: &mut Screen, label: &str) {
        screen.click(label, |s| s.frame(|ui| show(app, ui)));
    }

    fn scanned(dir: &Path, recycler: Recycler) -> (App, Screen) {
        let (mut app, mut screen) = (App::idle(recycler), Screen::new());
        app.input = dir.display().to_string();
        app.start(screen.context());
        wait(&mut app, &mut screen, "scanned in");
        // The list has to be drawn once more before its rows have a place.
        screen.frame(|ui| show(&mut app, ui));
        (app, screen)
    }

    #[test]
    fn recycles_several_items_after_asking() {
        let dir = Sandbox::new("app-several");
        let gone = [
            dir.file("big.bin", 4 * MB),
            dir.file("folder/a.bin", 2 * MB),
        ];
        let kept = dir.file("keep.bin", MB);
        let (mut app, mut screen) = scanned(&dir, stand_in);

        click(&mut app, &mut screen, "big.bin,");
        screen.modifiers = egui::Modifiers::COMMAND;
        click(&mut app, &mut screen, "folder, closed folder");
        screen.modifiers = egui::Modifiers::NONE;
        assert!(screen.shows("2 selected: 6.0 MB in 2 files"));

        click(&mut app, &mut screen, "Move to Recycle Bin");
        click(&mut app, &mut screen, "Cancel");
        assert!(app.confirm.is_none() && gone.iter().all(|f| f.exists()));

        click(&mut app, &mut screen, "Move to Recycle Bin");
        click(&mut app, &mut screen, "Recycle");
        wait(&mut app, &mut screen, "Deleted 2 items.");
        assert!(!gone[0].exists() && !dir.join("folder").exists() && kept.exists());
        let root = &app.loaded.as_ref().unwrap().root;
        assert_eq!((root.size, root.files), (MB as u64, 1));
    }

    #[test]
    fn delete_key_asks_and_escape_backs_out() {
        let dir = Sandbox::new("app-keys");
        let file = dir.file("one.bin", MB);
        let (mut app, mut screen) = scanned(&dir, stand_in);
        click(&mut app, &mut screen, "one.bin,");
        screen.press(Key::Delete, |s| s.frame(|ui| show(&mut app, ui)));
        assert_eq!(app.confirm, Some(vec![vec![0]]));
        screen.press(Key::Escape, |s| s.frame(|ui| show(&mut app, ui)));
        assert!(app.confirm.is_none() && file.exists());
    }

    #[test]
    fn nothing_is_deleted_during_a_scan() {
        let dir = Sandbox::new("app-scanning");
        dir.file("one.bin", MB);
        let (mut app, screen) = scanned(&dir, |_| panic!("must not be called"));
        app.selection.click(&[], &vec![0], false, false);
        app.start(screen.context());
        app.ask_to_delete();
        assert!(app.confirm.is_none());
        app.delete(screen.context(), &[vec![0]]);
        assert!(app.recycling.is_none());
    }

    #[test]
    fn no_scan_starts_while_items_are_leaving() {
        let dir = Sandbox::new("app-leaving");
        dir.file("one.bin", MB);
        let (mut app, screen) = scanned(&dir, |_| Err("Cancelled.".into()));
        app.delete(screen.context(), &[vec![0]]);
        assert!(app.recycling.is_some());
        app.start(screen.context());
        assert!(app.running.is_none());
    }

    #[test]
    fn protected_and_scanned_folders_are_refused() {
        let dir = Sandbox::new("app-refused");
        dir.file("one.bin", MB);
        let (mut app, screen) = scanned(&dir, |_| panic!("must not be called"));
        app.delete(screen.context(), &[vec![]]);
        assert!(app.message.contains("the folder that was scanned"));

        // As if the scan had been of the whole drive.
        let windows = Node::file("Windows", 1);
        let root = Node::folder("C:\\", vec![windows]);
        app.loaded = Some(Loaded::new("C:\\".into(), root, 0));
        app.delete(screen.context(), &[vec![0]]);
        assert!(app.recycling.is_none());
        assert!(
            app.message.contains("belongs to Windows"),
            "{}",
            app.message
        );
    }

    #[test]
    fn zooming_passes_through_folders_shown_as_one() {
        let pair = vec![Node::file("x", 5), Node::file("y", 4)];
        let chain = Node::folder("a", vec![Node::folder("b", vec![Node::folder("c", pair)])]);
        let root = Node::folder("root", vec![chain, Node::file("z", 3)]);
        let (file, inside) = (vec![0, 0, 0, 1], vec![0, 0, 0]);
        assert_eq!(zoom_in(&root, &vec![], &file), inside);
        assert_eq!(
            zoom_in(&root, &inside, &file),
            inside,
            "a file is not zoomed into"
        );
        assert_eq!(zoom_in(&root, &vec![], &vec![1]), Vec::<usize>::new());
        assert_eq!(zoom_out(&root, &inside), Vec::<usize>::new());
    }

    #[test]
    fn typed_paths_are_tidied() {
        let dir = Sandbox::new("app-typed");
        dir.file("sub/one.bin", MB);
        let (app, _) = scanned(&dir.join("sub").join("..").join("sub"), stand_in);
        assert_eq!(app.loaded.unwrap().path, dir.join("sub"));
    }

    #[test]
    fn searching_from_the_window() {
        let dir = Sandbox::new("app-search");
        dir.file("sub/needle.bin", MB);
        dir.file("other.bin", MB);
        let (mut app, mut screen) = scanned(&dir, stand_in);
        app.query = "NEEDLE".into();
        app.search(screen.context());
        wait(&mut app, &mut screen, "needle.bin,");
        assert!(!screen.shows("other.bin,"));
    }
}
