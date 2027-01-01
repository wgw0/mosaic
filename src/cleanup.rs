//! The Cleanup screen: measure, mark, confirm, clean.

use crate::clean::{self, App, Counter, Target};
use crate::kinds::human;
use crate::system;
use crate::task::Task;
use crate::treemap;
use eframe::egui::{
    self, vec2, Align2, Color32, CornerRadius, FontId, Rect, RichText, Sense, Stroke, Ui,
};
use std::collections::HashSet;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering::Relaxed};
use std::sync::Arc;
use std::task::Poll;
use std::time::{Duration, Instant};

const COLORS: [Color32; 6] = [
    Color32::from_rgb(184, 48, 104),
    Color32::from_rgb(134, 58, 158),
    Color32::from_rgb(20, 128, 180),
    Color32::from_rgb(24, 140, 92),
    Color32::from_rgb(40, 104, 180),
    Color32::from_rgb(164, 116, 46),
];

struct Item {
    target: Target,
    bytes: u64,
    files: u64,
    marked: bool,
}

/// One marked item being cleaned. `done` counts up towards `bytes`.
struct Job {
    name: &'static str,
    bytes: u64,
    color: Color32,
    done: Arc<Counter>,
}

struct Cleaning {
    jobs: Vec<Job>,
    current: Arc<AtomicUsize>,
    stop: Arc<AtomicBool>,
    /// Ends with the programs whose files were left because they were open.
    task: Task<Vec<&'static str>>,
}

/// The open "Delete these for good?" window.
struct Confirming {
    running: HashSet<String>,
    checked: Instant,
}

pub struct Cleanup {
    items: Vec<Item>,
    measured: bool,
    measuring: Option<Task<Vec<Item>>>,
    confirming: Option<Confirming>,
    cleaning: Option<Cleaning>,
    result: String,
    /// What may be cleaned and which programs are open. Tests swap these.
    targets: fn() -> Vec<Target>,
    running: fn() -> HashSet<String>,
}

impl Default for Cleanup {
    fn default() -> Self {
        Cleanup {
            items: Vec::new(),
            measured: false,
            measuring: None,
            confirming: None,
            cleaning: None,
            result: String::new(),
            targets: || clean::targets(|k| std::env::var_os(k).map(Into::into)),
            running: system::running,
        }
    }
}

/// The program that has to be closed before this can be cleaned, if it is open.
fn blocked_by(target: &Target, running: &HashSet<String>) -> Option<App> {
    target.app.filter(|app| running.contains(app.exe))
}

impl Cleanup {
    fn measure(&mut self, ctx: &egui::Context) {
        let targets = self.targets;
        self.measuring = Some(Task::start(ctx, move || {
            let measure = |target| {
                let counter = Counter::default();
                clean::run(&target, false, &counter, &AtomicBool::new(false));
                Item {
                    target,
                    bytes: counter.bytes.load(Relaxed),
                    files: counter.files.load(Relaxed),
                    marked: false,
                }
            };
            let mut items: Vec<Item> = targets().into_iter().map(measure).collect();
            items.sort_by_key(|i| std::cmp::Reverse(i.bytes));
            items
        }));
        self.measured = true;
    }

    fn clean(&mut self, ctx: &egui::Context) {
        let mut jobs = Vec::new();
        let mut work = Vec::new();
        for item in self.items.iter().filter(|i| i.marked && i.files > 0) {
            let done = Arc::new(Counter::default());
            jobs.push(Job {
                name: item.target.name,
                bytes: item.bytes,
                color: COLORS[jobs.len() % COLORS.len()],
                done: done.clone(),
            });
            work.push((item.target.clone(), done));
        }
        let stop = Arc::new(AtomicBool::new(false));
        let current = Arc::new(AtomicUsize::new(0));
        let (halt, at, running) = (stop.clone(), current.clone(), self.running);
        let task = Task::start(ctx, move || {
            let mut left = Vec::new();
            for (i, (target, done)) in work.iter().enumerate() {
                at.store(i, Relaxed);
                if halt.load(Relaxed) {
                    break;
                }
                // Looked up each time, as a program may have been opened since.
                match blocked_by(target, &running()) {
                    Some(app) => left.push(app.name),
                    None => clean::run(target, true, done, &halt),
                }
            }
            left
        });
        self.cleaning = Some(Cleaning {
            jobs,
            current,
            stop,
            task,
        });
    }

    fn poll(&mut self, ctx: &egui::Context) {
        if let Some(Poll::Ready(items)) = self.measuring.as_ref().map(Task::poll) {
            self.measuring = None;
            match items {
                Some(items) => self.items = items,
                None => self.result = "Measuring failed. Try Measure again.".into(),
            }
        }
        let Some(c) = &self.cleaning else { return };
        ctx.request_repaint_after(Duration::from_millis(100));
        let Poll::Ready(left) = c.task.poll() else {
            return;
        };
        let sum = |f: fn(&Counter) -> u64| c.jobs.iter().map(|j| f(&j.done)).sum::<u64>();
        self.result = format!(
            "Removed {} files, freeing {}. {} were in use or protected and were left.",
            sum(|d| d.files.load(Relaxed)),
            human(sum(|d| d.bytes.load(Relaxed))),
            sum(|d| d.skipped.load(Relaxed)),
        );
        match left {
            None => self.result += " Cleaning stopped early because of a fault.",
            Some(apps) => {
                for app in apps {
                    self.result += &format!(" {app} is open, so its files were left.");
                }
            }
        }
        self.cleaning = None;
        self.measure(ctx);
    }

    /// True while a question is waiting, so nothing behind it should react.
    pub fn asking(&self) -> bool {
        self.confirming.is_some()
    }

    pub fn show(&mut self, ui: &mut Ui) {
        if !self.measured {
            self.measure(ui.ctx());
        }
        if self.measuring.is_some() {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label("Measuring caches and temporary files...");
            });
            return;
        }
        if self.asking() {
            ui.disable();
        }
        let mut again = false;
        ui.horizontal(|ui| {
            if ui.button("Mark suggested").clicked() {
                for i in &mut self.items {
                    i.marked = i.target.suggested && i.files > 0;
                }
            }
            if ui.button("Clear marks").clicked() {
                self.items.iter_mut().for_each(|i| i.marked = false);
            }
            again = ui.button("Measure again").clicked();
        });
        if again {
            self.result.clear();
            self.measure(ui.ctx());
            return;
        }
        if !self.result.is_empty() {
            ui.label(RichText::new(&self.result).color(Color32::from_rgb(110, 200, 150)));
        }
        ui.separator();

        egui::ScrollArea::vertical().show(ui, |ui| {
            egui::Grid::new("cleanup")
                .num_columns(4)
                .spacing([20.0, 10.0])
                .striped(true)
                .show(ui, |ui| {
                    for item in &mut self.items {
                        let t = &item.target;
                        let where_ = t
                            .roots
                            .iter()
                            .map(|r| r.display().to_string())
                            .collect::<Vec<_>>()
                            .join("\n");
                        ui.add_enabled(
                            item.files > 0,
                            egui::Checkbox::new(&mut item.marked, t.name),
                        )
                        .on_hover_text(where_);
                        ui.label(human(item.bytes));
                        ui.label(if t.suggested { "" } else { "Review" });
                        ui.label(t.why);
                        ui.end_row();
                    }
                });
        });
    }

    /// The bottom bar of the Cleanup screen.
    pub fn footer(&mut self, ui: &mut Ui) {
        let marked = self.items.iter().filter(|i| i.marked);
        let (count, bytes) = marked.fold((0, 0), |(n, b), i| (n + 1, b + i.bytes));
        ui.horizontal(|ui| {
            ui.label(format!("{count} marked, {}", human(bytes)));
            ui.label("Deleted permanently, not moved to the Recycle Bin.");
            let idle = self.measuring.is_none() && self.cleaning.is_none() && !self.asking();
            let button =
                egui::Button::new("Clean marked items...").fill(Color32::from_rgb(160, 52, 58));
            if ui.add_enabled(idle && count > 0, button).clicked() {
                self.confirming = Some(Confirming {
                    running: (self.running)(),
                    checked: Instant::now(),
                });
            }
        });
    }

    /// Confirmation and progress windows. Runs on every screen.
    pub fn windows(&mut self, ctx: &egui::Context) {
        self.poll(ctx);
        self.confirm_window(ctx);
        self.progress_window(ctx);
    }

    fn confirm_window(&mut self, ctx: &egui::Context) {
        let Some(asking) = &mut self.confirming else {
            return;
        };
        // Keeps up as programs are closed.
        if asking.checked.elapsed() > Duration::from_secs(1) {
            asking.running = (self.running)();
            asking.checked = Instant::now();
        }
        ctx.request_repaint_after(Duration::from_secs(1));

        let marked: Vec<&Item> = self.items.iter().filter(|i| i.marked).collect();
        let open = |i: &Item| blocked_by(&i.target, &asking.running);
        let any = marked.iter().any(|i| open(i).is_none());
        let (mut yes, mut no) = (false, false);
        window("Delete these for good?").show(ctx, |ui| {
            for i in &marked {
                let (name, size) = (i.target.name, human(i.bytes));
                ui.label(format!("{name}: {size} in {} files", i.files));
                if let Some(app) = open(i) {
                    let text = format!("{} is open. Close it, or this will be left.", app.name);
                    ui.label(RichText::new(text).color(Color32::from_rgb(230, 180, 80)));
                }
            }
            ui.add_space(8.0);
            ui.label("This cannot be undone.");
            ui.horizontal(|ui| {
                no = ui.button("Cancel").clicked();
                let delete = egui::Button::new("Delete permanently");
                yes = ui.add_enabled(any, delete).clicked();
            });
        });
        no |= ctx.input(|i| i.key_pressed(egui::Key::Escape));
        if yes || no {
            self.confirming = None;
        }
        if yes {
            self.clean(ctx);
        }
    }

    /// A box per item, draining from the top as it is cleaned.
    fn progress_window(&mut self, ctx: &egui::Context) {
        let Some(c) = &self.cleaning else { return };
        window("Cleaning").show(ctx, |ui| {
            let at = c.current.load(Relaxed);
            let Some(job) = c.jobs.get(at) else { return };
            ui.label(format!("{} ({} of {})", job.name, at + 1, c.jobs.len()));
            ui.label(RichText::new("Files that are in use stay where they are.").weak());

            let (area, _) = ui.allocate_exact_size(vec2(520.0, 240.0), Sense::hover());
            let sizes: Vec<u64> = c.jobs.iter().map(|j| j.bytes.max(1)).collect();
            let painter = ui.painter_at(area);
            for (job, rect) in c.jobs.iter().zip(treemap::layout(&sizes, area)) {
                let rect = rect.shrink(1.0);
                let freed = job.done.bytes.load(Relaxed);
                let left = 1.0 - (freed as f32 / job.bytes.max(1) as f32).min(1.0);
                painter.rect_filled(rect, CornerRadius::ZERO, Color32::from_rgb(10, 14, 20));
                let fill = Rect::from_min_max(
                    rect.left_bottom() - vec2(0.0, rect.height() * left),
                    rect.right_bottom(),
                );
                painter.rect_filled(fill, CornerRadius::ZERO, job.color);
                painter.rect_stroke(
                    rect,
                    CornerRadius::ZERO,
                    Stroke::new(1.0_f32, Color32::from_gray(60)),
                    egui::StrokeKind::Inside,
                );
                painter.with_clip_rect(rect).text(
                    rect.min + vec2(6.0, 4.0),
                    Align2::LEFT_TOP,
                    format!("{}\n{}", job.name, human(job.bytes)),
                    FontId::proportional(13.0),
                    Color32::WHITE,
                );
            }

            let total: u64 = c.jobs.iter().map(|j| j.bytes).sum();
            let freed: u64 = c.jobs.iter().map(|j| j.done.bytes.load(Relaxed)).sum();
            let files: u64 = c.jobs.iter().map(|j| j.done.files.load(Relaxed)).sum();
            let share = (freed as f32 / total.max(1) as f32).min(1.0);
            ui.add(
                egui::ProgressBar::new(share)
                    .show_percentage()
                    .desired_width(520.0),
            );
            ui.label(format!("{files} files removed, {} freed", human(freed)));
            if ui.button("Stop").clicked() {
                c.stop.store(true, Relaxed);
            }
        });
    }
}

fn window(title: &str) -> egui::Window<'_> {
    egui::Window::new(title)
        .collapsible(false)
        .resizable(false)
        .anchor(Align2::CENTER_CENTER, vec2(0.0, 0.0))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::{Sandbox, Screen};
    use std::path::PathBuf;

    fn target(folder: &str, app: Option<App>) -> Target {
        Target {
            name: if app.is_some() {
                "Browser cache"
            } else {
                "Old files"
            },
            why: "For a test",
            roots: vec![folder_for(folder)],
            min_age: Duration::ZERO,
            prefix: None,
            suggested: true,
            app,
        }
    }

    /// Where `Sandbox::new(name)` is, as the stand-ins below cannot hold one.
    fn folder_for(name: &str) -> PathBuf {
        std::env::temp_dir().join(format!("mosaic-{name}-{}", std::process::id()))
    }

    fn frame(screen: &mut Screen, cleanup: &mut Cleanup) {
        screen.frame(|ui| {
            egui::Panel::bottom("footer").show(ui, |ui| cleanup.footer(ui));
            egui::CentralPanel::default().show(ui, |ui| cleanup.show(ui));
            cleanup.windows(ui.ctx());
        });
    }

    fn until(screen: &mut Screen, cleanup: &mut Cleanup, label: &str) {
        screen.wait_for(label, |screen| frame(screen, cleanup));
    }

    fn click(screen: &mut Screen, cleanup: &mut Cleanup, label: &str) {
        screen.click(label, |screen| frame(screen, cleanup));
    }

    #[test]
    fn measures_asks_and_cleans() {
        let dir = Sandbox::new("screen");
        let file = dir.file("sub/a.tmp", 2048);
        let mut screen = Screen::new();
        let mut cleanup = Cleanup {
            targets: || vec![target("screen", None)],
            running: HashSet::new,
            ..Default::default()
        };
        until(&mut screen, &mut cleanup, "Old files");
        assert!(screen.shows("2.0 KB"));

        click(&mut screen, &mut cleanup, "Clean marked items...");
        assert!(!cleanup.asking(), "nothing is marked yet");
        click(&mut screen, &mut cleanup, "Mark suggested");
        click(&mut screen, &mut cleanup, "Clean marked items...");
        assert!(screen.shows("This cannot be undone."));
        click(&mut screen, &mut cleanup, "Cancel");
        assert!(!cleanup.asking() && file.exists());

        click(&mut screen, &mut cleanup, "Clean marked items...");
        click(&mut screen, &mut cleanup, "Delete permanently");
        until(&mut screen, &mut cleanup, "Removed 1 files, freeing 2.0 KB");
        assert!(!file.exists() && dir.exists());
    }

    #[test]
    fn leaves_the_files_of_open_programs() {
        const APP: App = App {
            name: "Browser",
            exe: "browser.exe",
        };
        let dirs = [Sandbox::new("closed-app"), Sandbox::new("open-app")];
        let files = dirs.each_ref().map(|d| d.file("a.tmp", 10));
        let mut screen = Screen::new();
        let mut cleanup = Cleanup {
            targets: || vec![target("closed-app", None), target("open-app", Some(APP))],
            running: || HashSet::from(["browser.exe".into()]),
            ..Default::default()
        };
        until(&mut screen, &mut cleanup, "Browser cache");
        click(&mut screen, &mut cleanup, "Mark suggested");
        click(&mut screen, &mut cleanup, "Clean marked items...");
        assert!(screen.shows("Browser is open. Close it, or this will be left."));
        click(&mut screen, &mut cleanup, "Delete permanently");
        until(
            &mut screen,
            &mut cleanup,
            "Browser is open, so its files were left.",
        );
        assert!(!files[0].exists());
        assert!(files[1].exists());
    }
}
