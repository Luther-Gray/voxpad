//! Dependency-free file browser used by the Files dock.
//!
//! Find a path with `std::fs`, hand the chosen path back to the caller, and let
//! the caller run the matching `ops::` action. No native dialog crate is pinned.

use bevy::prelude::*;
use bevy_egui::egui;
use std::path::{Path, PathBuf};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum DialogMode {
    #[default]
    Project,
    Pack,
    Palette,
}

impl DialogMode {
    fn extension(self) -> &'static str {
        match self {
            DialogMode::Project => "voxpad",
            DialogMode::Pack => "vxsp",
            DialogMode::Palette => "json",
        }
    }

    fn title(self) -> &'static str {
        match self {
            DialogMode::Project => "Project",
            DialogMode::Pack => "Export pack",
            DialogMode::Palette => "Load palette",
        }
    }

    fn matches(self, path: &Path) -> bool {
        path.extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case(self.extension()))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FileAction {
    LoadProject,
    SaveProject,
    SavePack,
    LoadPalette,
}

#[derive(Resource, Default)]
pub struct FileDialog {
    open: bool,
    mode: DialogMode,
    dir: PathBuf,
    dir_input: String,
    path_input: String,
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

impl FileDialog {
    pub fn is_open(&self) -> bool {
        self.open
    }

    pub fn close(&mut self) {
        self.open = false;
    }

    /// Open at the parent directory of `path`, preselecting it.
    pub fn open_with(&mut self, mode: DialogMode, path: &str) {
        self.open = true;
        self.mode = mode;
        self.path_input = path.to_owned();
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
                    if !is_dir && !self.mode.matches(&entry.path()) {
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

    fn action_path(&self, mut path: PathBuf) -> Result<PathBuf, String> {
        if path.is_dir() {
            return Err("choose a file name, not a directory".to_owned());
        }
        if path.extension().is_none() {
            path.set_extension(self.mode.extension());
        }
        if path.as_os_str().is_empty() {
            return Err("enter a file path".to_owned());
        }
        Ok(path)
    }
}

/// Expand a leading `~` against `$HOME`.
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

/// Draw the dialog. Returns the confirmed action and path; the caller runs it
/// and closes the dialog on success.
pub fn draw_file_dialog(
    ctx: &egui::Context,
    dialog: &mut FileDialog,
) -> Option<(FileAction, PathBuf)> {
    if !dialog.open {
        return None;
    }
    let mut open = dialog.open;
    let mut close = false;
    let mut request: Option<(FileAction, PathBuf)> = None;

    egui::Window::new(dialog.mode.title())
        .collapsible(false)
        .resizable(true)
        .default_width(620.0)
        .default_height(460.0)
        .min_width(460.0)
        .anchor(egui::Align2::CENTER_CENTER, egui::Vec2::ZERO)
        .open(&mut open)
        .show(ctx, |ui| {
            ui.label(
                egui::RichText::new(match dialog.mode {
                    DialogMode::Project => "Directories and .voxpad files are listed.",
                    DialogMode::Pack => "Directories and .vxsp files are listed.",
                    DialogMode::Palette => "Directories and .json files are listed.",
                })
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
                .id_salt("file-dialog-list")
                .max_height(250.0)
                .show(ui, |ui| {
                    if dialog.entries.is_empty() {
                        ui.weak("(nothing here)");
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
                                dialog.path_input = entry.path.display().to_string();
                            }
                        }
                        if response.double_clicked() && !entry.is_dir {
                            match dialog.mode {
                                DialogMode::Project => {
                                    request = Some((FileAction::LoadProject, entry.path));
                                }
                                DialogMode::Palette => {
                                    request = Some((FileAction::LoadPalette, entry.path));
                                }
                                DialogMode::Pack => {
                                    dialog.path_input = entry.path.display().to_string();
                                }
                            }
                        }
                    }
                });
            ui.separator();
            ui.horizontal(|ui| {
                ui.label("File:");
                let width = (ui.available_width() - 44.0).max(180.0);
                ui.add(egui::TextEdit::singleline(&mut dialog.path_input).desired_width(width));
            });
            ui.horizontal(|ui| {
                let path = expand_tilde(&dialog.path_input);
                match dialog.mode {
                    DialogMode::Project => {
                        if ui.button("Load").clicked() {
                            match dialog.action_path(path.clone()) {
                                Ok(path) => request = Some((FileAction::LoadProject, path)),
                                Err(error) => dialog.error = Some(error),
                            }
                        }
                        if ui.button("Save as…").clicked() {
                            match dialog.action_path(path.clone()) {
                                Ok(path) => request = Some((FileAction::SaveProject, path)),
                                Err(error) => dialog.error = Some(error),
                            }
                        }
                    }
                    DialogMode::Pack => {
                        if ui.button("Export").clicked() {
                            match dialog.action_path(path.clone()) {
                                Ok(path) => request = Some((FileAction::SavePack, path)),
                                Err(error) => dialog.error = Some(error),
                            }
                        }
                    }
                    DialogMode::Palette => {
                        if ui.button("Load palette").clicked() {
                            match dialog.action_path(path.clone()) {
                                Ok(path) => request = Some((FileAction::LoadPalette, path)),
                                Err(error) => dialog.error = Some(error),
                            }
                        }
                    }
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
    request
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extension_filter_matches_case_insensitively() {
        assert!(DialogMode::Project.matches(Path::new("a.voxpad")));
        assert!(DialogMode::Pack.matches(Path::new("A.VXSP")));
        assert!(DialogMode::Palette.matches(Path::new("PALETTE.JSON")));
        assert!(!DialogMode::Project.matches(Path::new("a.json")));
    }

    #[test]
    fn tilde_expands_against_home_only_at_the_front() {
        let home = std::env::var_os("HOME").map(PathBuf::from).unwrap_or_default();
        assert_eq!(expand_tilde("~"), home);
        assert_eq!(expand_tilde("~/palettes/a.json"), home.join("palettes/a.json"));
        assert_eq!(expand_tilde("/tmp/~/a.json"), PathBuf::from("/tmp/~/a.json"));
    }

    #[test]
    fn missing_extensions_are_added_for_saves() {
        let dialog = FileDialog {
            mode: DialogMode::Pack,
            ..FileDialog::default()
        };
        assert_eq!(
            dialog.action_path(PathBuf::from("/tmp/thing")).unwrap(),
            PathBuf::from("/tmp/thing.vxsp")
        );
    }
}
