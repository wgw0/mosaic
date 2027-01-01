//! The Cleanup screen: measure, mark, confirm, clean.

use crate::app::human;
use crate::clean::{self, Counter, Target};
use crate::treemap;
use eframe::egui::{
    self, vec2, Align2, Color32, FontId, Rect, RichText, Rounding, Sense, Stroke, Ui,
};
use std::sync::atomic::Ordering::Relaxed;
use std::sync::{mpsc, Arc};
use std::time::Duration;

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
    current: mpsc::Receiver<usize>,
    at: usize,
    stop: Arc<std::sync::atomic::AtomicBool>,
}

#[derive(Default)]
pub struct Cleanup {
    items: Vec<Item>,
    measured: bool,
    measuring: Option<mpsc::Receiver<Vec<Item>>>,
    confirming: bool,
    cleaning: Option<Cleaning>,
    result: String,
}

impl Cleanup {
    fn measure(&mut self, ctx: egui::Context) {
        let (send, receive) = mpsc::channel();
        std::thread::spawn(move || {
            let targets = clean::targets(|k| std::env::var_os(k).map(Into::into));
            let mut items: Vec<Item> = targets
                .into_iter()
                .map(|target| {
                    let counter = Counter::default();
                    clean::run(&target, false, &counter);
                    Item {
                        target,
                        bytes: counter.bytes.load(Relaxed),
                        files: counter.files.load(Relaxed),
                        marked: false,
                    }
                })
                .collect();
            items.sort_by(|a, b| b.bytes.cmp(&a.bytes));
            let _ = send.send(items);
            ctx.request_repaint();
        });
        self.measuring = Some(receive);
        self.measured = true;
    }

    fn clean(&mut self, ctx: egui::Context) {
        let stop = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let mut jobs = Vec::new();
        let mut work = Vec::new();
        for (i, item) in self
            .items
            .iter()
            .filter(|i| i.marked && i.files > 0)
            .enumerate()
        {
            let done = Arc::new(Counter::default());
            jobs.push(Job {
                name: item.target.name,
                bytes: item.bytes,
                color: COLORS[i % COLORS.len()],
                done: done.clone(),
            });
            work.push((item.target.clone(), done));
        }
        let (send, current) = mpsc::channel();
        let halt = stop.clone();
        std::thread::spawn(move || {
            for (i, (target, done)) in work.iter().enumerate() {
                if halt.load(Relaxed) {
                    break;
                }
                let _ = send.send(i);
                // Passes a Stop press on to the item in progress.
                std::thread::scope(|scope| {
                    let job = scope.spawn(|| clean::run(target, true, done));
                    while !job.is_finished() {
                        if halt.load(Relaxed) {
                            done.stop.store(true, Relaxed);
                        }
                        std::thread::sleep(Duration::from_millis(30));
                    }
                });
                ctx.request_repaint();
            }
            // Dropping `send` tells the window that cleaning has finished.
            drop(send);
            ctx.request_repaint();
        });
        self.cleaning = Some(Cleaning {
            jobs,
            current,
            at: 0,
            stop,
        });
    }

    fn poll(&mut self, ctx: &egui::Context) {
        if let Some(items) = self.measuring.as_ref().and_then(|r| r.try_recv().ok()) {
            self.items = items;
            self.measuring = None;
        }
        let Some(c) = &mut self.cleaning else { return };
        ctx.request_repaint_after(Duration::from_millis(100));
        loop {
            match c.current.try_recv() {
                Ok(i) => c.at = i,
                Err(mpsc::TryRecvError::Empty) => return,
                Err(mpsc::TryRecvError::Disconnected) => break,
            }
        }
        let sum = |f: fn(&Counter) -> u64| c.jobs.iter().map(|j| f(&j.done)).sum::<u64>();
        self.result = format!(
            "Removed {} files, freeing {}. {} were in use or protected and were left.",
            sum(|d| d.files.load(Relaxed)),
            human(sum(|d| d.bytes.load(Relaxed))),
            sum(|d| d.skipped.load(Relaxed)),
        );
        self.cleaning = None;
        self.measure(ctx.clone());
    }

    pub fn show(&mut self, ui: &mut Ui) {
        if !self.measured {
            self.measure(ui.ctx().clone());
        }
        if self.measuring.is_some() {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label("Measuring caches and temporary files...");
            });
            return;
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
            self.measure(ui.ctx().clone());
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
            let idle = self.measuring.is_none() && self.cleaning.is_none();
            let button =
                egui::Button::new("Clean marked items...").fill(Color32::from_rgb(160, 52, 58));
            if ui.add_enabled(idle && count > 0, button).clicked() {
                self.confirming = true;
            }
        });
    }

    /// Confirmation and progress windows. Runs on every screen.
    pub fn windows(&mut self, ctx: &egui::Context) {
        self.poll(ctx);
        if self.confirming {
            self.confirm_window(ctx);
        }
        self.progress_window(ctx);
    }

    fn confirm_window(&mut self, ctx: &egui::Context) {
        let (mut yes, mut no) = (false, false);
        window("Delete these for good?").show(ctx, |ui| {
            for i in self.items.iter().filter(|i| i.marked) {
                ui.label(format!(
                    "{}: {} in {} files",
                    i.target.name,
                    human(i.bytes),
                    i.files
                ));
            }
            ui.add_space(8.0);
            ui.label("This cannot be undone.");
            ui.horizontal(|ui| {
                no = ui.button("Cancel").clicked();
                yes = ui.button("Delete permanently").clicked();
            });
        });
        if yes {
            self.confirming = false;
            self.clean(ctx.clone());
        } else if no {
            self.confirming = false;
        }
    }

    /// A box per item, draining from the top as it is cleaned.
    fn progress_window(&mut self, ctx: &egui::Context) {
        let Some(c) = &self.cleaning else { return };
        window("Cleaning").show(ctx, |ui| {
            let Some(job) = c.jobs.get(c.at) else { return };
            ui.label(format!("{} ({} of {})", job.name, c.at + 1, c.jobs.len()));
            ui.label(RichText::new("Files that are in use stay where they are.").weak());

            let (area, _) = ui.allocate_exact_size(vec2(520.0, 240.0), Sense::hover());
            let sizes: Vec<u64> = c.jobs.iter().map(|j| j.bytes.max(1)).collect();
            let painter = ui.painter_at(area);
            for (job, rect) in c.jobs.iter().zip(treemap::layout(&sizes, area)) {
                let rect = rect.shrink(1.0);
                let freed = job.done.bytes.load(Relaxed);
                let left = 1.0 - (freed as f32 / job.bytes.max(1) as f32).min(1.0);
                painter.rect_filled(rect, Rounding::ZERO, Color32::from_rgb(10, 14, 20));
                let fill = Rect::from_min_max(
                    rect.left_bottom() - vec2(0.0, rect.height() * left),
                    rect.right_bottom(),
                );
                painter.rect_filled(fill, Rounding::ZERO, job.color);
                painter.rect_stroke(
                    rect,
                    Rounding::ZERO,
                    Stroke::new(1.0_f32, Color32::from_gray(60)),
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
