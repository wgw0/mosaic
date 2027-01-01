//! The Security screen, and the Defender scan it shares with Explore.

use crate::system;
use crate::task::Task;
use crate::threats::{self, Findings, Flag, Verdict};
use eframe::egui::{self, Color32, RichText, Ui};
use std::collections::{HashMap, VecDeque};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::task::Poll;

const GREEN: Color32 = Color32::from_rgb(110, 200, 150);
const RED: Color32 = Color32::from_rgb(235, 100, 90);
const AMBER: Color32 = Color32::from_rgb(230, 180, 80);

#[derive(Default)]
pub struct Security {
    found: Option<Findings>,
    checking: Option<Task<Findings>>,
    scanning: Option<(PathBuf, Task<(Verdict, String)>)>,
    /// Waiting for Defender after the one in `scanning`.
    queue: VecDeque<PathBuf>,
    results: HashMap<PathBuf, Verdict>,
    result: Option<(PathBuf, Verdict, String)>,
    saved: String,
}

/// Checks Downloads and the temporary folder, wherever they have been moved to.
fn check_usual_folders() -> Findings {
    let downloads = system::downloads();
    let lost = downloads.is_none();
    let folders: Vec<PathBuf> = downloads
        .into_iter()
        .chain([std::env::temp_dir()])
        .collect();
    let mut found = threats::check(&folders);
    if lost {
        found
            .gaps
            .push("Could not find your Downloads folder".into());
    }
    found
}

impl Security {
    fn check(&mut self, ctx: &egui::Context) {
        self.checking = Some(Task::start(ctx, check_usual_folders));
        self.saved.clear();
    }

    /// One Defender scan at a time.
    pub fn scan(&mut self, path: &Path, ctx: &egui::Context) {
        if self.scanning.is_some() {
            return;
        }
        let target = path.to_path_buf();
        let task = Task::start(ctx, move || threats::defender_scan(&target));
        self.scanning = Some((path.to_path_buf(), task));
        self.result = None;
    }

    pub fn busy(&self) -> bool {
        self.scanning.is_some() || !self.queue.is_empty()
    }

    pub fn poll(&mut self, ctx: &egui::Context) {
        if let Some(Poll::Ready(found)) = self.checking.as_ref().map(Task::poll) {
            self.found = Some(found.unwrap_or_else(|| Findings {
                gaps: vec!["The check stopped early because of a fault in Mosaic".into()],
                ..Default::default()
            }));
            self.checking = None;
        }
        let Some((path, task)) = &self.scanning else {
            return;
        };
        if let Poll::Ready(result) = task.poll() {
            let crashed = || (Verdict::Failed, "The scan could not be run.".into());
            let (verdict, output) = result.unwrap_or_else(crashed);
            self.results.insert(path.clone(), verdict);
            self.result = Some((path.clone(), verdict, output));
            self.scanning = None;
            if let Some(next) = self.queue.pop_front() {
                self.scan(&next, ctx);
            }
        }
    }

    fn scan_all(&mut self, ctx: &egui::Context) {
        let Some(found) = &self.found else { return };
        self.results.clear();
        self.queue = found.flags.iter().map(|f| f.path.clone()).collect();
        if let Some(first) = self.queue.pop_front() {
            self.scan(&first, ctx);
        }
    }

    /// Progress or result of the latest Defender scan.
    pub fn status(&self, ui: &mut Ui) {
        if let Some((path, _)) = &self.scanning {
            ui.horizontal(|ui| {
                ui.spinner();
                let more = match self.queue.len() {
                    0 => String::new(),
                    n => format!("({n} more to go) "),
                };
                ui.label(format!("Defender is scanning {more}{}", path.display()));
            });
        }
        if let Some((path, verdict, output)) = &self.result {
            let (color, text) = match verdict {
                Verdict::Clean => (
                    GREEN,
                    "Defender found no threats. That does not prove it is safe:",
                ),
                Verdict::Threat => (
                    RED,
                    "Defender found a threat. Open Windows Security to deal with it:",
                ),
                Verdict::Failed => (AMBER, "Defender could not scan this (hover for details):"),
            };
            ui.label(RichText::new(format!("{text} {}", path.display())).color(color))
                .on_hover_text(output.trim());
        }
    }

    /// Writes the list to a new text file in Downloads and shows it.
    fn save(&mut self) {
        let Some(found) = &self.found else { return };
        let Some(downloads) = system::downloads() else {
            self.saved = "Could not find your Downloads folder.".into();
            return;
        };
        let (date, stamp) = now();
        let path = downloads.join(format!("mosaic-report-{stamp}.txt"));
        let text = report(&date, found, &self.results);
        // `create_new` never overwrites an existing file.
        let written = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)
            .and_then(|mut f| f.write_all(text.as_bytes()));
        match written {
            Ok(()) => {
                reveal(&path);
                self.saved = format!("Saved {}", path.display());
            }
            Err(e) => self.saved = format!("Could not save the report: {e}"),
        }
    }

    pub fn show(&mut self, ui: &mut Ui) {
        // The first visit checks straight away, as Cleanup does.
        if self.found.is_none() && self.checking.is_none() {
            self.check(ui.ctx());
        }
        let count = self.found.as_ref().map_or(0, |f| f.flags.len());
        let (mut check, mut all, mut stop, mut save) = (false, false, false, false);
        ui.horizontal(|ui| {
            if self.checking.is_some() {
                ui.spinner();
                ui.label("Checking Downloads and temporary files...");
                return;
            }
            let idle = !self.busy();
            check = ui
                .add_enabled(idle, egui::Button::new("Check Downloads and Temp"))
                .clicked();
            all = ui
                .add_enabled(
                    idle && count > 0,
                    egui::Button::new("Scan all with Defender"),
                )
                .clicked();
            if !self.queue.is_empty() {
                stop = ui.button("Stop after this one").clicked();
            }
            save = ui
                .add_enabled(self.found.is_some(), egui::Button::new("Save report"))
                .clicked();
        });
        if check {
            self.check(ui.ctx());
        }
        if all {
            self.scan_all(ui.ctx());
        }
        if stop {
            self.queue.clear();
        }
        if save {
            self.save();
        }
        ui.label("Flags mean a file is worth checking, not that it is malware.");
        if !self.saved.is_empty() {
            ui.label(&self.saved);
        }
        self.status(ui);
        ui.separator();

        let mut scan = None;
        if let Some(Findings { flags, gaps }) = &self.found {
            for gap in gaps {
                ui.label(RichText::new(gap).color(AMBER));
            }
            // Explore can scan files too, so count only the ones listed here.
            let results = flags.iter().filter_map(|f| self.results.get(&f.path));
            let scanned = results.clone().count();
            let threats = results.filter(|&&v| v == Verdict::Threat).count();
            ui.label(match (flags.len(), gaps.is_empty()) {
                (0, true) => "Nothing stood out.".into(),
                (0, false) => "Nothing stood out in what could be checked.".into(),
                (n, _) => {
                    format!("{n} worth checking, {scanned} scanned, {threats} reported as a threat")
                }
            });
            let idle = !self.busy();
            let row = ui.spacing().interact_size.y;
            let area = egui::ScrollArea::vertical().auto_shrink(false);
            area.show_rows(ui, row, flags.len(), |ui, range| {
                for flag in &flags[range] {
                    ui.horizontal(|ui| {
                        if ui
                            .add_enabled(idle, egui::Button::new("Scan with Defender"))
                            .clicked()
                        {
                            scan = Some(flag.path.clone());
                        }
                        if ui.button("Show in folder").clicked() {
                            reveal(&flag.path);
                        }
                        if let Some(verdict) = self.results.get(&flag.path) {
                            let color = match verdict {
                                Verdict::Clean => GREEN,
                                Verdict::Threat => RED,
                                Verdict::Failed => AMBER,
                            };
                            ui.label(RichText::new(word(Some(verdict))).color(color));
                        }
                        ui.label(RichText::new(flag.reason).strong());
                        ui.label(flag.path.display().to_string());
                        if !flag.copies.is_empty() {
                            let all: Vec<String> = flag
                                .copies
                                .iter()
                                .map(|p| p.display().to_string())
                                .collect();
                            ui.label(RichText::new(format!("+{} identical", all.len())).weak())
                                .on_hover_text(all.join("\n"));
                        }
                    });
                }
            });
        }
        if let Some(path) = scan {
            self.scan(&path, ui.ctx());
        }
    }
}

fn word(verdict: Option<&Verdict>) -> &'static str {
    match verdict {
        Some(Verdict::Clean) => "No threats found",
        Some(Verdict::Threat) => "THREAT",
        Some(Verdict::Failed) => "Scan failed",
        None => "Not scanned",
    }
}

/// File names can hide control or text-reversing characters, so spell those out.
fn plain(path: &Path) -> String {
    path.display()
        .to_string()
        .chars()
        .map(|c| {
            if c.is_control() || matches!(c, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}') {
                c.escape_unicode().to_string()
            } else {
                c.to_string()
            }
        })
        .collect()
}

fn report(date: &str, found: &Findings, results: &HashMap<PathBuf, Verdict>) -> String {
    let mut out = format!(
        "Mosaic security report, {date}\r\n\
         {} files flagged in Downloads and Temp.\r\n\
         A flag means a file is worth checking, not that it is malware.\r\n\
         \"No threats found\" does not prove a file is safe.\r\n",
        found.flags.len()
    );
    for gap in &found.gaps {
        out.push_str(&format!("NOT CHECKED: {gap}\r\n"));
    }
    for Flag {
        path,
        reason,
        copies,
    } in &found.flags
    {
        out.push_str(&format!(
            "\r\n{}\r\n  Flag: {reason}\r\n  Defender: {}\r\n",
            plain(path),
            word(results.get(path))
        ));
        for copy in copies {
            out.push_str(&format!("  Identical copy: {}\r\n", plain(copy)));
        }
    }
    out
}

/// Local time, for people and for a file name.
fn now() -> (String, String) {
    #[cfg(windows)]
    {
        // SAFETY: GetLocalTime only fills in the structure it is given.
        let t = unsafe {
            let mut t = std::mem::zeroed();
            windows_sys::Win32::System::SystemInformation::GetLocalTime(&mut t);
            t
        };
        (
            format!(
                "{}-{:02}-{:02} {:02}:{:02}",
                t.wYear, t.wMonth, t.wDay, t.wHour, t.wMinute
            ),
            format!(
                "{}{:02}{:02}-{:02}{:02}{:02}",
                t.wYear, t.wMonth, t.wDay, t.wHour, t.wMinute, t.wSecond
            ),
        )
    }
    #[cfg(not(windows))]
    {
        ("unknown date".into(), "undated".into())
    }
}

/// Opens File Explorer with the file selected. Nothing is run.
fn reveal(path: &Path) {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        // Windows file names cannot contain quotes, so this stays one argument.
        let _ = std::process::Command::new("explorer.exe")
            .raw_arg(format!("/select,\"{}\"", path.display()))
            .spawn();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn report_lists_results_and_exposes_hidden_characters() {
        let flags = vec![
            Flag {
                path: "C:\\a\u{202e}fdp.exe".into(),
                reason: "Hidden",
                copies: vec!["C:\\copy.exe".into()],
            },
            Flag {
                path: "C:\\b.vbs".into(),
                reason: "Script",
                copies: Vec::new(),
            },
        ];
        let results = HashMap::from([(flags[1].path.clone(), Verdict::Clean)]);
        let found = Findings {
            flags,
            gaps: vec!["Could not look inside C:\\locked".into()],
        };
        let text = report("today", &found, &results);
        assert!(text.contains("NOT CHECKED: Could not look inside C:\\locked"));
        assert!(!text.contains('\u{202e}'));
        assert!(text.contains("\\u{202e}"));
        assert!(text.contains("Defender: Not scanned"));
        assert!(text.contains("Identical copy: C:\\copy.exe"));
        assert!(text.contains("Defender: No threats found"));
    }
}
