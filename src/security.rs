//! The Security screen, and the Defender scan it shares with Explore.

use crate::threats::{self, Flag, Verdict};
use eframe::egui::{self, Color32, RichText, Ui};
use std::collections::{HashMap, VecDeque};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::mpsc;

const GREEN: Color32 = Color32::from_rgb(110, 200, 150);
const RED: Color32 = Color32::from_rgb(235, 100, 90);
const AMBER: Color32 = Color32::from_rgb(230, 180, 80);

#[derive(Default)]
pub struct Security {
    flags: Option<Vec<Flag>>,
    checking: Option<mpsc::Receiver<Vec<Flag>>>,
    scanning: Option<(PathBuf, mpsc::Receiver<(Verdict, String)>)>,
    /// Waiting for Defender after the one in `scanning`.
    queue: VecDeque<PathBuf>,
    results: HashMap<PathBuf, Verdict>,
    result: Option<(PathBuf, Verdict, String)>,
    saved: String,
}

impl Security {
    fn check(&mut self, ctx: egui::Context) {
        let folders: Vec<PathBuf> = [("USERPROFILE", "Downloads"), ("LOCALAPPDATA", "Temp")]
            .iter()
            .filter_map(|(var, sub)| Some(PathBuf::from(std::env::var_os(var)?).join(sub)))
            .filter(|p| p.is_absolute())
            .collect();
        let (send, receive) = mpsc::channel();
        std::thread::spawn(move || {
            let _ = send.send(threats::check(&folders));
            ctx.request_repaint();
        });
        self.checking = Some(receive);
        self.saved.clear();
    }

    /// One Defender scan at a time.
    pub fn scan(&mut self, path: &Path, ctx: egui::Context) {
        if self.scanning.is_some() {
            return;
        }
        let (send, receive) = mpsc::channel();
        let target = path.to_path_buf();
        std::thread::spawn(move || {
            let _ = send.send(threats::defender_scan(&target));
            ctx.request_repaint();
        });
        self.scanning = Some((path.to_path_buf(), receive));
        self.result = None;
    }

    pub fn busy(&self) -> bool {
        self.scanning.is_some() || !self.queue.is_empty()
    }

    pub fn poll(&mut self, ctx: &egui::Context) {
        if let Some(flags) = self.checking.as_ref().and_then(|r| r.try_recv().ok()) {
            self.flags = Some(flags);
            self.checking = None;
        }
        if let Some((path, receive)) = &self.scanning {
            if let Ok((verdict, output)) = receive.try_recv() {
                self.results.insert(path.clone(), verdict);
                self.result = Some((path.clone(), verdict, output));
                self.scanning = None;
                if let Some(next) = self.queue.pop_front() {
                    self.scan(&next, ctx.clone());
                }
            }
        }
    }

    fn scan_all(&mut self, ctx: egui::Context) {
        let Some(flags) = &self.flags else { return };
        self.results.clear();
        self.queue = flags.iter().map(|f| f.path.clone()).collect();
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
        let Some(flags) = &self.flags else { return };
        let Some(home) = std::env::var_os("USERPROFILE").map(PathBuf::from) else {
            self.saved = "Could not find your Downloads folder.".into();
            return;
        };
        let (date, stamp) = now();
        let path = home
            .join("Downloads")
            .join(format!("mosaic-report-{stamp}.txt"));
        let text = report(&date, flags, &self.results);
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
        if self.flags.is_none() && self.checking.is_none() {
            self.check(ui.ctx().clone());
        }
        let count = self.flags.as_ref().map_or(0, Vec::len);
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
                .add_enabled(self.flags.is_some(), egui::Button::new("Save report"))
                .clicked();
        });
        if check {
            self.check(ui.ctx().clone());
        }
        if all {
            self.scan_all(ui.ctx().clone());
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
        if let Some(flags) = &self.flags {
            let threats = self
                .results
                .values()
                .filter(|&&v| v == Verdict::Threat)
                .count();
            ui.label(match flags.len() {
                0 => "Nothing stood out.".into(),
                n => format!(
                    "{n} worth checking, {} scanned, {threats} reported as a threat",
                    self.results.len()
                ),
            });
            let idle = !self.busy();
            egui::ScrollArea::vertical()
                .auto_shrink(false)
                .show(ui, |ui| {
                    for flag in flags {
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
            self.scan(&path, ui.ctx().clone());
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

fn report(date: &str, flags: &[Flag], results: &HashMap<PathBuf, Verdict>) -> String {
    let mut out = format!(
        "Mosaic security report, {date}\r\n\
         {} files flagged in Downloads and Temp.\r\n\
         A flag means a file is worth checking, not that it is malware.\r\n\
         \"No threats found\" does not prove a file is safe.\r\n",
        flags.len()
    );
    for f in flags {
        out.push_str(&format!(
            "\r\n{}\r\n  Flag: {}\r\n  Defender: {}\r\n",
            plain(&f.path),
            f.reason,
            word(results.get(&f.path))
        ));
        for copy in &f.copies {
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
        let flags = [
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
        let text = report("today", &flags, &results);
        assert!(!text.contains('\u{202e}'));
        assert!(text.contains("\\u{202e}"));
        assert!(text.contains("Defender: Not scanned"));
        assert!(text.contains("Identical copy: C:\\copy.exe"));
        assert!(text.contains("Defender: No threats found"));
    }
}
