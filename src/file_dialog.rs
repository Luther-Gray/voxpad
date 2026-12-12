//! Small dependency-free palette file browser.
//!
//! Bevy/egui has no built-in file dialog and the project does not pin a native
//! dialog crate, so this walks directories with `std::fs` and shows the result
//! in an `egui::Window`. It lists directories and `.json` files; anything else
//! can still be typed into the path field.

use crate::ops;
use crate::render::RenderState;
use crate::state::Editor;
use bevy::prelude::*;
use bevy_egui::egui;
use std::path::{Path, PathBuf};

#[derive(Resource, Default)]
pub struct PaletteDialog {
    open: bool,
    dir: PathBuf,
    dir_input: String,
    manual: String,
    error: Option<String>,
    entries: Vec<Entry>,
    selected: Option<PathBuf>,
}

#[derive(Clone)]
struct Entry {
    name: String,
    path: PathBuf,
    is_dir: bool,
}

impl PaletteDialog {
    pub fn is_open(&self) -> bool {
        self.open
    }

    /// Open at the parent directory of `path` (or the path itself if it is a
    /// directory), preselecting the current palette path.
    pub fn open_from(&mut self, path: &str) {
        self.open = true;
        self.manual = path.to_owned();
        self.selected = None;
        self.error = None;
        let start = expand_tilde(path);
        let dir = if start.is_dir() {
            start
        } else {
            start
                .parent()
                .filter(|parent| !parent.as_os_str().is_empty())
                .map(Path::to_path_buf)
                .or_else(|| std::env::current_dir().ok())
                .unwrap_or_else(|| PathBuf::from("."))
        };
        self.set_dir(dir);
    }

    fn set_dir(&mut self, dir: PathBuf) {
        self.dir = std::fs::canonicalize(&dir).unwrap_or(dir);
        self.refresh();
    }

    fn refresh(&mut self) {
        self.entries.clear();
        self.error = None;
        match std::fs::read_dir(&self.dir) {
            Ok(reader) => {
                for entry in reader.flatten() {
                    let name = entry.file_name().to_string_lossy().into_owned();
                    if name.starts_with('.') {
                        continue;
                    }
                    let is_dir = entry.file_type().map(|kind| kind.is_dir()).unwrap_or(false);
                    if !is_dir && !is_json(&entry.path()) {
                        continue;
                    }
                    self.entries.push(Entry {
                        path: entry.path(),
                        name,
                        is_dir,
                    });
                }
                self.entries.sort_by(|a, b| {
                    b.is_dir
                        .cmp(&a.is_dir)
                        .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
                });
            }
            Err(err) => {
                self.error = Some(format!("cannot read {}: {err}", self.dir.display()));
            }
        }
        self.dir_input = self.dir.display().to_string();
    }
}

fn is_json(path: &Path) -> bool {
    path.extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("json"))
}

/// Expand a leading `~` against `$HOME` (the only shell shortcut worth having).
fn expand_tilde(path: &str) -> PathBuf {
    let path = path.trim();
    if path == "~" {
        if let Some(home) = std::env::var_os("HOME") {
            return PathBuf::from(home);
        }
    }
    if let Some(rest) = path.strip_prefix("~/") {
        if let Some(home) = std::env::var_os("HOME") {
            return PathBuf::from(home).join(rest);
        }
    }
    PathBuf::from(path)
}

pub fn draw_palette_dialog(
    ctx: &egui::Context,
    editor: &mut Editor,
    render: &mut RenderState,
    dialog: &mut PaletteDialog,
) {
    if !dialog.open {
        return;
    }
    let mut open = dialog.open;
    let mut close = false;
    let mut load_request: Option<PathBuf> = None;

    egui::Window::new("Load palette")
        .collapsible(false)
        .resizable(true)
        .default_width(620.0)
        .default_height(460.0)
        .min_width(460.0)
        .anchor(egui::Align2::CENTER_CENTER, egui::Vec2::ZERO)
        .open(&mut open)
        .show(ctx, |ui| {
            ui.label(
                egui::RichText::new(
                    "Directories and .json files are listed. Type any path in the File field.",
                )
                .small()
                .weak(),
            );
            ui.horizontal(|ui| {
                if ui.button("Up").clicked() {
                    if let Some(parent) = dialog.dir.parent() {
                        dialog.set_dir(parent.to_path_buf());
                    }
                }
                let width = (ui.available_width() - 120.0).max(180.0);
                ui.add(egui::TextEdit::singleline(&mut dialog.dir_input).desired_width(width));
                if ui.button("Go").clicked() {
                    let dir = expand_tilde(&dialog.dir_input);
                    if dir.is_dir() {
                        dialog.set_dir(dir);
                    } else {
                        dialog.error = Some(format!("not a directory: {}", dir.display()));
                    }
                }
            });
            if let Some(error) = dialog.error.clone() {
                ui.colored_label(egui::Color32::from_rgb(255, 120, 110), error);
            }
            egui::ScrollArea::vertical()
                .id_salt("palette-dialog-list")
                .max_height(250.0)
                .show(ui, |ui| {
                    if dialog.entries.is_empty() {
                        ui.weak("(no directories or .json files here)");
                    }
                    for entry in dialog.entries.clone() {
                        let selected = dialog.selected.as_deref() == Some(entry.path.as_path());
                        let label = if entry.is_dir {
                            format!("[dir]  {}", entry.name)
                        } else {
                            format!("       {}", entry.name)
                        };
                        let response = ui.selectable_label(selected, label);
                        if response.clicked() {
                            if entry.is_dir {
                                dialog.set_dir(entry.path.clone());
                            } else {
                                dialog.selected = Some(entry.path.clone());
                                dialog.manual = entry.path.display().to_string();
                            }
                        }
                        if response.double_clicked() && !entry.is_dir {
                            load_request = Some(entry.path);
                        }
                    }
                });
            ui.separator();
            ui.horizontal(|ui| {
                ui.label("File:");
                let width = (ui.available_width() - 44.0).max(180.0);
                ui.add(egui::TextEdit::singleline(&mut dialog.manual).desired_width(width));
            });
            ui.horizontal(|ui| {
                if ui.button("Load palette").clicked() {
                    load_request = Some(expand_tilde(&dialog.manual));
                }
                if ui.button("Cancel").clicked() {
                    close = true;
                }
            });
        });

    if close {
        open = false;
    }
    dialog.open = open;

    if let Some(path) = load_request {
        editor.palette_path = path.display().to_string();
        if ops::load_palette_file(editor, render) {
            dialog.open = false;
        } else if let Some(parent) = path.parent() {
            dialog.set_dir(parent.to_path_buf());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn json_filter_is_case_insensitive() {
        assert!(is_json(Path::new("palette.json")));
        assert!(is_json(Path::new("PALETTE.JSON")));
        assert!(!is_json(Path::new("palette.json.bak")));
        assert!(!is_json(Path::new("palette")));
    }

    #[test]
    fn tilde_expands_against_home_only_at_the_front() {
        let home = std::env::var_os("HOME").map(PathBuf::from).unwrap_or_default();
        assert_eq!(expand_tilde("~"), home);
        assert_eq!(expand_tilde("~/palettes/a.json"), home.join("palettes/a.json"));
        assert_eq!(expand_tilde("/tmp/~/a.json"), PathBuf::from("/tmp/~/a.json"));
    }
}
