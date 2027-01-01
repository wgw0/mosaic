//! The Security screen, and the Defender scan it shares with Explore.

use crate::threats::{self, Flag, Verdict};
use eframe::egui::{self, Color32, RichText, Ui};
use std::path::{Path, PathBuf};
use std::sync::mpsc;

#[derive(Default)]
pub struct Security {
    flags: Option<Vec<Flag>>,
    checking: Option<mpsc::Receiver<Vec<Flag>>>,
    scanning: Option<(PathBuf, mpsc::Receiver<(Verdict, String)>)>,
    result: Option<(PathBuf, Verdict, String)>,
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
        self.scanning.is_some()
    }

    pub fn poll(&mut self) {
        if let Some(flags) = self.checking.as_ref().and_then(|r| r.try_recv().ok()) {
            self.flags = Some(flags);
            self.checking = None;
        }
        if let Some((path, receive)) = &self.scanning {
            if let Ok((verdict, output)) = receive.try_recv() {
                self.result = Some((path.clone(), verdict, output));
                self.scanning = None;
            }
        }
    }

    /// Progress or result of the latest Defender scan.
    pub fn status(&self, ui: &mut Ui) {
        if let Some((path, _)) = &self.scanning {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label(format!("Defender is scanning {}", path.display()));
            });
        }
        if let Some((path, verdict, output)) = &self.result {
            let (color, text) = match verdict {
                Verdict::Clean => (
                    Color32::from_rgb(110, 200, 150),
                    "Defender found no threats. That does not prove it is safe:",
                ),
                Verdict::Threat => (
                    Color32::from_rgb(235, 100, 90),
                    "Defender found a threat. Open Windows Security to deal with it:",
                ),
                Verdict::Failed => (
                    Color32::from_rgb(230, 180, 80),
                    "Defender could not scan this (hover for details):",
                ),
            };
            ui.label(RichText::new(format!("{text} {}", path.display())).color(color))
                .on_hover_text(output.trim());
        }
    }

    pub fn show(&mut self, ui: &mut Ui) {
        // The first visit checks straight away, as Cleanup does.
        if self.flags.is_none() && self.checking.is_none() {
            self.check(ui.ctx().clone());
        }
        if self.checking.is_some() {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label("Checking Downloads and temporary files...");
            });
        } else if ui.button("Check Downloads and Temp").clicked() {
            self.check(ui.ctx().clone());
        }
        ui.label("Flags mean a file is worth checking, not that it is malware.");
        self.status(ui);
        ui.separator();

        let mut scan = None;
        if let Some(flags) = &self.flags {
            ui.label(match flags.len() {
                0 => "Nothing stood out.".into(),
                n => format!("{n} worth checking"),
            });
            let idle = !self.busy();
            egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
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
                        ui.label(RichText::new(flag.reason).strong());
                        ui.label(flag.path.display().to_string());
                    });
                }
            });
        }
        if let Some(path) = scan {
            self.scan(&path, ui.ctx().clone());
        }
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
