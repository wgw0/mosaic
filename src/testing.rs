//! Helpers for tests: throwaway folders, and a window that only exists in memory.

use eframe::egui::{self, pos2, vec2, Event, Key, Modifiers, PointerButton, Pos2, RawInput, Rect};
use std::ops::Deref;
use std::path::{Path, PathBuf};
use std::{env, fs, process};

/// A folder under the temporary folder, removed again when dropped.
pub struct Sandbox(PathBuf);

impl Sandbox {
    /// `name` must differ between tests, as they run at the same time.
    pub fn new(name: &str) -> Sandbox {
        let dir = env::temp_dir().join(format!("mosaic-{name}-{}", process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        Sandbox(dir)
    }

    /// Writes a file of this many bytes, making its folders first.
    pub fn file(&self, path: &str, bytes: usize) -> PathBuf {
        let file = self.0.join(path);
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        fs::write(&file, vec![b'x'; bytes]).unwrap();
        file
    }

    /// Makes a junction inside the sandbox to another folder in it.
    pub fn junction(&self, link: &str, target: &str) {
        // `mklink` takes anything after a forward slash for an option.
        let plain = |path: &str| self.0.join(path.replace('/', "\\"));
        let made = process::Command::new("cmd")
            .args(["/C", "mklink", "/J"])
            .arg(plain(link))
            .arg(plain(target))
            .output()
            .unwrap();
        assert!(made.status.success());
    }
}

impl Deref for Sandbox {
    type Target = Path;
    fn deref(&self) -> &Path {
        &self.0
    }
}

impl Drop for Sandbox {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// Runs the interface without a window. It finds things by the names given to
/// screen readers, so a control without a name cannot be tested or read out.
pub struct Screen {
    ctx: egui::Context,
    time: f64,
    events: Vec<Event>,
    pub modifiers: Modifiers,
    named: Vec<(String, Rect)>,
}

impl Screen {
    pub fn new() -> Screen {
        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        Screen {
            ctx,
            time: 0.0,
            events: Vec::new(),
            modifiers: Modifiers::NONE,
            named: Vec::new(),
        }
    }

    pub fn context(&self) -> &egui::Context {
        &self.ctx
    }

    /// Draws one frame, half a second after the last, with any waiting input.
    pub fn frame(&mut self, mut draw: impl FnMut(&mut egui::Ui)) {
        self.time += 0.5;
        let mut events = vec![Event::ModifiersChanged(self.modifiers)];
        events.append(&mut self.events);
        let input = RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1000.0, 600.0))),
            time: Some(self.time),
            events,
            ..Default::default()
        };
        let output = self.ctx.run_ui(input, |ui| draw(ui));
        let update = output.platform_output.accesskit_update.clone();
        output.drop_without_applying_deltas();
        let nodes = update.unwrap().nodes;
        self.named = nodes
            .iter()
            .filter_map(|(_, node)| {
                let b = node.bounds()?;
                let (from, to) = (
                    pos2(b.x0 as f32, b.y0 as f32),
                    pos2(b.x1 as f32, b.y1 as f32),
                );
                Some((
                    node.label().or(node.value())?.to_string(),
                    Rect::from_min_max(from, to),
                ))
            })
            .collect();
    }

    /// Where something whose name contains `label` was drawn.
    pub fn find(&self, label: &str) -> Option<Rect> {
        let exact = self.named.iter().find(|n| n.0 == label);
        let found = exact.or_else(|| self.named.iter().find(|n| n.0.contains(label)));
        found.map(|n| n.1)
    }

    pub fn shows(&self, label: &str) -> bool {
        self.find(label).is_some()
    }

    /// Draws frames until something shows, giving background work time to finish.
    pub fn wait_for(&mut self, label: &str, mut frame: impl FnMut(&mut Screen)) {
        for _ in 0..500 {
            frame(self);
            if self.shows(label) {
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        panic!("never showed {label:?}, only {:?}", self.named);
    }

    pub fn pointer(&mut self, pos: Pos2, pressed: Option<bool>) {
        self.events.push(Event::PointerMoved(pos));
        if let Some(pressed) = pressed {
            self.events.push(Event::PointerButton {
                pos,
                button: PointerButton::Primary,
                pressed,
                modifiers: self.modifiers,
            });
        }
    }

    pub fn click_at(&mut self, pos: Pos2, mut frame: impl FnMut(&mut Screen)) {
        for pressed in [true, false] {
            self.pointer(pos, Some(pressed));
            frame(self);
        }
        // Shows what the click did.
        frame(self);
    }

    pub fn click(&mut self, label: &str, frame: impl FnMut(&mut Screen)) {
        let found = self.find(label);
        let rect = found.unwrap_or_else(|| panic!("no {label:?} in {:?}", self.named));
        self.click_at(rect.center(), frame);
    }

    pub fn press(&mut self, key: Key, mut frame: impl FnMut(&mut Screen)) {
        for pressed in [true, false] {
            self.events.push(Event::Key {
                key,
                physical_key: None,
                pressed,
                repeat: false,
                modifiers: self.modifiers,
            });
        }
        frame(self);
        frame(self);
    }
}
