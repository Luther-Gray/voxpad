//! Shared editor state. All mutation of the document goes through
//! `voxpad-core`; this file only holds the app-side selection/tool state.

use bevy::prelude::*;
use bevy_egui::egui;
use voxpad_core::grid::LayerStack;
use voxpad_core::history::History;
use voxpad_core::light::{Light, LIGHT_MAX};
use voxpad_core::mirror::Mirror;
use voxpad_core::palette::{load_palette, demo_palette, Palette};
use voxpad_core::sculpt::{BisectPlane, GrabState, SculptMode, SculptParams};
use voxpad_core::select::{AabbSel, Mask, SelectOp, Selection};
use voxpad_core::shapes::ShapeKind;
use voxpad_core::picking::Hit;
use std::path::{Path, PathBuf};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tool {
    Brush,
    Eraser,
    Paint,
    Eyedropper,
    Line,
    Shape,
    Sculpt,
    Select,
    Mask,
    Move,
    Extrude,
}

impl Tool {
    pub const ALL: [Tool; 11] = [
        Tool::Brush,
        Tool::Eraser,
        Tool::Paint,
        Tool::Eyedropper,
        Tool::Line,
        Tool::Shape,
        Tool::Sculpt,
        Tool::Select,
        Tool::Mask,
        Tool::Move,
        Tool::Extrude,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Tool::Brush => "Brush",
            Tool::Eraser => "Eraser",
            Tool::Paint => "Paint",
            Tool::Eyedropper => "Eyedropper",
            Tool::Line => "Line",
            Tool::Shape => "Shape",
            Tool::Sculpt => "Sculpt",
            Tool::Select => "Select",
            Tool::Mask => "Mask",
            Tool::Move => "Move",
            Tool::Extrude => "Extrude",
        }
    }

    pub fn shortcut(self) -> &'static str {
        match self {
            Tool::Brush => "B",
            Tool::Eraser => "E",
            Tool::Paint => "P",
            Tool::Eyedropper => "I",
            Tool::Line => "L",
            Tool::Shape => "S",
            Tool::Sculpt => "C",
            Tool::Select => "V",
            Tool::Mask => "K",
            Tool::Move => "G",
            Tool::Extrude => "X",
        }
    }

    pub fn description(self) -> &'static str {
        match self {
            Tool::Brush => "Paint the active material on the hit face. Shift-click draws a line from the last brush position.",
            Tool::Eraser => "Remove voxels on the active layer. Uses the brush size from the tool options.",
            Tool::Paint => "Recolour solid voxels without changing their shape. Double-click a connected region to flood it.",
            Tool::Eyedropper => "Pick the material under the cursor. Hold Alt to borrow the eyedropper, release to return.",
            Tool::Line => "Click a start cell, then click again to draw a 3D line of the active material.",
            Tool::Shape => "Drag out a cube, sphere, rectangle or ellipse. Shift locks the aspect ratio.",
            Tool::Sculpt => "Clay strips, bisect, smooth, crease, grab or flatten with a sized brush.",
            Tool::Select => "Drag an AABB on a face; double-click floods the connected region. Ctrl+D deselects.",
            Tool::Mask => "Paint an allow-list for edits. Empty mask means no restriction. Double-click floods a mask region.",
            Tool::Move => "Drag the selected AABB to translate its solid voxels. Arrow keys nudge on the face plane.",
            Tool::Extrude => "Aim at an exposed face and drag along its normal to pull or carve the connected face region.",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MaskMode {
    Brush,
    Box,
}

impl MaskMode {
    pub fn label(self) -> &'static str {
        match self {
            MaskMode::Brush => "Brush",
            MaskMode::Box => "Box",
        }
    }
}

#[derive(Clone, Debug, Default)]
pub struct Status {
    pub text: String,
    pub error: bool,
}

impl Status {
    pub fn info(&mut self, text: impl Into<String>) {
        self.text = text.into();
        self.error = false;
    }

    pub fn error(&mut self, text: impl Into<String>) {
        self.text = text.into();
        self.error = true;
    }
}

/// An in-progress drag of a light along one world axis.
#[derive(Clone, Copy, Debug)]
pub struct LightAxisDrag {
    pub id: u8,
    pub axis: usize,
    /// Light position when the drag started.
    pub start: Vec3,
    /// Axis parameter under the cursor when the drag started.
    pub param: f32,
}

/// An in-progress box-select drag. `base` is the selection before the drag so
/// Add/Subtract previews stay stable while the box grows.
#[derive(Clone, Debug)]
pub struct SelectDrag {
    pub anchor: IVec3,
    pub axis: usize,
    pub base: Selection,
    pub op: SelectOp,
    /// Last box applied, to avoid rebuilding the set when the hit cell is stable.
    pub preview: Option<AabbSel>,
}

/// World-space bisect preview shared by the input, overlay and quad mesh.
#[derive(Clone, Debug)]
pub struct BisectPreview {
    pub plane: BisectPlane,
    pub pivot: Vec3,
    pub line: (Vec3, Vec3),
    pub u: Vec3,
    pub v: Vec3,
    pub half_span: f32,
    pub extent: f32,
}

#[derive(Clone, Debug)]
pub struct BisectState {
    /// Locked pivot world point; `None` means the line follows the cursor.
    pub pivot: Option<Vec3>,
    pub pivot_screen: Vec2,
    pub angle: f32,
    pub discard_right: bool,
    pub cap: bool,
    pub preview: Option<BisectPreview>,
    /// Right-mouse press position and whether it has moved (click unlocks).
    pub rmb_press: Option<(Vec2, bool)>,
}

impl Default for BisectState {
    fn default() -> Self {
        Self {
            pivot: None,
            pivot_screen: Vec2::ZERO,
            angle: 0.0,
            discard_right: false,
            cap: true,
            preview: None,
            rmb_press: None,
        }
    }
}

/// An in-progress Move drag. `original` is the selection at press time; the
/// preview only rebuilds when the cell delta actually changes.
#[derive(Clone, Debug)]
pub struct MoveDrag {
    pub start: IVec3,
    pub original: Selection,
    pub preview_delta: IVec3,
}

#[derive(Resource)]
pub struct Editor {
    pub palette: Palette,
    pub palette_source: String,
    pub layers: LayerStack,
    pub history: History,
    pub tool: Tool,
    pub previous_tool: Tool,
    pub material_slot: u8,
    pub mirror: Mirror,
    pub lighting: bool,
    /// Show the fixed 16 × 32 × 8 player stand-in beside the volume.
    pub show_player_scale: bool,
    pub brush_radius: u32,
    pub mask_radius: u32,
    pub mask_mode: MaskMode,
    pub mask_anchor: Option<(IVec3, usize)>,
    pub mask_preview: Option<AabbSel>,
    pub lights: Vec<Light>,
    pub dragging_light: Option<u8>,
    pub light_drag_normal: Vec3,
    pub light_drag_point: Vec3,
    pub light_drag_offset: Vec3,
    pub light_axis_drag: Option<LightAxisDrag>,
    pub light_notice: Option<String>,
    pub expanded_tool: Option<Tool>,
    pub shape_kind: ShapeKind,
    pub sculpt_mode: SculptMode,
    pub sculpt_params: SculptParams,
    /// Previous clay stamp centre (stroke direction) for the current gesture.
    pub sculpt_previous: Option<IVec3>,
    /// Frozen grab capture for the current gesture.
    pub sculpt_grab: Option<GrabState>,
    pub grab_anchor: Vec3,
    pub grab_normal: Vec3,
    pub bisect: BisectState,
    pub selection: Option<Selection>,
    /// Bumped on every selection replacement; the ants outline caches on it.
    pub selection_revision: u64,
    pub mask: Mask,
    pub project_name: String,
    pub project_path: String,
    pub palette_path: String,
    pub pack_path: String,
    /// Most-recent-first project paths (persisted under ~/.config/voxpad).
    pub recent_projects: Vec<String>,
    /// Most-recent-first palette copies (persisted under ~/.config/voxpad).
    pub recent_palettes: Vec<String>,
    /// Volume edge used by the New Project control (all axes equal).
    pub new_dims: u16,
    /// Anchor in the stamp's local frame (bounds-min origin).
    pub anchor: [u16; 3],
    pub placement_flags: u8,
    pub status: Status,
    pub error_detail: Option<String>,
    pub last_hit: Option<Hit>,
    pub last_place_cell: Option<IVec3>,
    pub line_anchor: Option<IVec3>,
    pub shape_anchor: Option<(IVec3, usize)>,
    pub select_drag: Option<SelectDrag>,
    pub move_anchor: Option<MoveDrag>,
    pub extrude_anchor: Option<(IVec3, IVec3)>,
    pub extrude_region: Vec<IVec3>,
    pub extrude_distance: i32,
    /// Screen-space displacement of one voxel along the captured face normal.
    pub extrude_screen_step: Vec2,
    pub extrude_start_cursor: Vec2,
    pub stroke_active: bool,
    pub suppress_press: bool,
    pub last_click_time: f64,
    pub last_click_cell: Option<IVec3>,
    pub alt_sticky: bool,
}

impl Editor {
    pub fn new(palette: Palette, palette_source: impl Into<String>) -> Self {
        let material_slot = palette.paintable_slots().next().unwrap_or(0);
        let dims = voxpad_core::grid::DEFAULT_DIMS;
        Self {
            palette,
            palette_source: palette_source.into(),
            layers: LayerStack::new(dims),
            history: History::default(),
            tool: Tool::Brush,
            previous_tool: Tool::Brush,
            material_slot,
            mirror: Mirror::default(),
            lighting: false,
            show_player_scale: true,
            brush_radius: 1,
            mask_radius: 3,
            mask_mode: MaskMode::Box,
            mask_anchor: None,
            mask_preview: None,
            lights: Vec::new(),
            dragging_light: None,
            light_drag_normal: Vec3::Y,
            light_drag_point: Vec3::ZERO,
            light_drag_offset: Vec3::ZERO,
            light_axis_drag: None,
            light_notice: None,
            expanded_tool: Some(Tool::Brush),
            shape_kind: ShapeKind::Cube,
            sculpt_mode: SculptMode::ClayStrips,
            sculpt_params: SculptParams::default(),
            sculpt_previous: None,
            sculpt_grab: None,
            grab_anchor: Vec3::ZERO,
            grab_normal: Vec3::Y,
            bisect: BisectState::default(),
            selection: None,
            selection_revision: 0,
            mask: Mask::default(),
            project_name: "Untitled".to_owned(),
            project_path: "stamp.voxpad".to_owned(),
            palette_path: "palette.json".to_owned(),
            pack_path: "stamp.vxsp".to_owned(),
            recent_projects: Vec::new(),
            recent_palettes: Vec::new(),
            new_dims: 64,
            anchor: [0, 0, 0],
            placement_flags: 0,
            status: Status {
                text: "Ready — load the game palette, or paint with the demo palette.".to_owned(),
                error: false,
            },
            error_detail: None,
            last_hit: None,
            last_place_cell: None,
            line_anchor: None,
            shape_anchor: None,
            select_drag: None,
            move_anchor: None,
            extrude_anchor: None,
            extrude_region: Vec::new(),
            extrude_distance: 0,
            extrude_screen_step: Vec2::ZERO,
            extrude_start_cursor: Vec2::ZERO,
            stroke_active: false,
            suppress_press: false,
            last_click_time: -10.0,
            last_click_cell: None,
            alt_sticky: false,
        }
    }

    pub fn set_error(&mut self, error: voxpad_core::io_util::FormatError) {
        self.status.error(format!("{} problem(s)", error.offenders.len()));
        self.error_detail = Some(
            error
                .offenders
                .iter()
                .map(|line| format!("• {line}"))
                .collect::<Vec<_>>()
                .join("\n"),
        );
    }

    pub fn clear_error(&mut self) {
        self.error_detail = None;
        self.status.error = false;
    }

    pub fn active_layer(&self) -> usize {
        self.layers.active_index()
    }

    pub fn ensure_valid_material(&mut self) {
        let valid = self
            .palette
            .material(self.material_slot)
            .is_some_and(|material| material.identifier != 0);
        if !valid {
            self.material_slot = self.palette.paintable_slots().next().unwrap_or(0);
        }
    }

    /// True while any light is being dragged, freely or along one axis.
    pub fn dragging_any_light(&self) -> bool {
        self.dragging_light.is_some() || self.light_axis_drag.is_some()
    }

    /// Replace the selection and notify the outline cache.
    pub fn set_selection(&mut self, selection: Option<Selection>) {
        self.selection = selection;
        self.selection_revision = self.selection_revision.wrapping_add(1);
    }

    pub fn clear_selection(&mut self) {
        self.set_selection(None);
        self.select_drag = None;
        self.move_anchor = None;
    }

    fn persist_recent(&self) {
        let recent = voxpad_core::config::RecentFiles {
            projects: self.recent_projects.clone(),
            palettes: self.recent_palettes.clone(),
        };
        voxpad_core::config::save_recent(&recent);
    }

    pub fn note_recent_project(&mut self, path: &str) {
        if path.is_empty() {
            return;
        }
        let absolute = std::fs::canonicalize(path).unwrap_or_else(|_| PathBuf::from(path));
        voxpad_core::config::note_recent(&mut self.recent_projects, &absolute);
        self.persist_recent();
    }

    pub fn note_recent_palette(&mut self, path: &str) {
        if path.is_empty() {
            return;
        }
        let absolute = std::fs::canonicalize(path).unwrap_or_else(|_| PathBuf::from(path));
        voxpad_core::config::note_recent(&mut self.recent_palettes, &absolute);
        self.persist_recent();
    }

    /// Unlock/clear the bisect pivot and preview (tool switches, Esc, RMB).
    pub fn cancel_bisect(&mut self) {
        self.bisect.pivot = None;
        self.bisect.preview = None;
        self.bisect.rmb_press = None;
    }

    /// Switch tools; leaving Sculpt cancels any locked bisect pivot.
    pub fn set_tool(&mut self, tool: Tool) {
        self.tool = tool;
        if tool != Tool::Sculpt {
            self.cancel_bisect();
            self.sculpt_grab = None;
            self.sculpt_previous = None;
        }
    }

    pub fn next_light_id(&self) -> Option<u8> {
        if self.lights.len() >= LIGHT_MAX {
            return None;
        }
        (0..=u8::MAX).find(|id| !self.lights.iter().any(|light| light.id == *id))
    }

    pub fn add_light_at(&mut self, position: [f32; 3]) -> Option<u8> {
        let id = self.next_light_id()?;
        self.lights.push(Light {
            id,
            position,
            ..Light::default()
        });
        self.lights.sort_by_key(|light| light.id);
        Some(id)
    }
}

/// `--palette PATH`, `--palette=PATH` or `-p PATH`.
fn palette_arg_from<I: IntoIterator<Item = String>>(args: I) -> Option<PathBuf> {
    let mut args = args.into_iter();
    while let Some(arg) = args.next() {
        if arg == "--palette" || arg == "-p" {
            return args.next().map(PathBuf::from);
        }
        if let Some(value) = arg.strip_prefix("--palette=") {
            if !value.is_empty() {
                return Some(PathBuf::from(value));
            }
        }
    }
    None
}

fn config_dir() -> Option<PathBuf> {
    if let Some(path) = std::env::var_os("XDG_CONFIG_HOME") {
        if !path.is_empty() {
            return Some(PathBuf::from(path));
        }
    }
    std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".config"))
}

/// Default palette search order for non-explicit launches: working directory,
/// next to the executable, then `$XDG_CONFIG_HOME/voxpad`. Both the app's own
/// name and the game export's name are accepted.
fn palette_search_paths(
    cwd: Option<&Path>,
    exe_dir: Option<&Path>,
    config: Option<&Path>,
) -> Vec<PathBuf> {
    let mut out: Vec<PathBuf> = Vec::new();
    let mut push_dir = |base: &Path| {
        for name in ["palette.json", "voxpad_palette.json"] {
            let path = base.join(name);
            if !out.contains(&path) {
                out.push(path);
            }
        }
    };
    if let Some(dir) = cwd {
        push_dir(dir);
    }
    if let Some(dir) = exe_dir {
        push_dir(dir);
    }
    if let Some(dir) = config {
        push_dir(&dir.join("voxpad"));
    }
    out
}

pub fn setup_editor(mut commands: Commands) {
    let recent = voxpad_core::config::load_recent();
    let explicit = std::env::var_os("VOXPAD_PALETTE")
        .map(PathBuf::from)
        .filter(|path| !path.as_os_str().is_empty())
        .or_else(|| palette_arg_from(std::env::args().skip(1)));

    let cwd = std::env::current_dir().ok();
    let exe_dir = std::env::current_exe()
        .ok()
        .and_then(|exe| exe.parent().map(Path::to_path_buf));
    let config = config_dir();

    let mut candidates: Vec<PathBuf> = Vec::new();
    let push = |path: PathBuf, candidates: &mut Vec<PathBuf>| {
        if !candidates.contains(&path) {
            candidates.push(path);
        }
    };
    if let Some(path) = &explicit {
        push(path.clone(), &mut candidates);
    }
    // The config palette library is the default source once it has entries.
    for path in &recent.palettes {
        push(PathBuf::from(path), &mut candidates);
    }
    for path in voxpad_core::config::palette_library() {
        push(path, &mut candidates);
    }
    for path in palette_search_paths(cwd.as_deref(), exe_dir.as_deref(), config.as_deref()) {
        push(path, &mut candidates);
    }

    let mut loaded: Option<(PathBuf, Palette)> = None;
    let mut failure: Option<(PathBuf, voxpad_core::io_util::FormatError)> = None;
    let mut missing_explicit: Option<PathBuf> = None;
    for path in candidates {
        if explicit.as_ref() == Some(&path) && !path.is_file() {
            missing_explicit = Some(path);
            break;
        }
        if !path.is_file() {
            continue;
        }
        match load_palette(&path) {
            Ok(palette) => {
                loaded = Some((path, palette));
                break;
            }
            Err(error) => {
                // The file exists and was meant to be used; surface its real
                // error instead of silently pretending nothing was there.
                failure = Some((path, error));
                break;
            }
        }
    }

    let mut editor = if let Some((path, palette)) = loaded {
        let source = format!(
            "Loaded {} ({} materials)",
            path.display(),
            palette.materials().len()
        );
        let mut editor = Editor::new(palette, source);
        editor.palette_path = path.display().to_string();
        editor
    } else {
        let mut editor = Editor::new(
            demo_palette(),
            "Demo palette — no readable palette.json found".to_owned(),
        );
        if let Some(path) = missing_explicit {
            editor.palette_path = path.display().to_string();
            editor.status.error(format!(
                "Palette {} does not exist; using the demo palette.",
                path.display()
            ));
        } else if let Some((path, error)) = failure {
            editor.palette_path = path.display().to_string();
            editor.palette_source = format!(
                "Demo palette — {} failed to load ({} problem(s))",
                path.display(),
                error.offenders.len()
            );
            editor.set_error(error);
        } else {
            editor.status.info(
                "No palette.json found in the working directory, next to the executable, or in ~/.config/voxpad — using the demo palette. Use Choose… in the Palette field, or launch with --palette <path>.",
            );
        }
        editor
    };

    editor.recent_projects = recent.projects;
    editor.recent_palettes = recent.palettes;
    if editor.error_detail.is_none() {
        editor.status.info(editor.palette_source.clone());
    }
    commands.insert_resource(editor);
}

/// Set by the UI pass each frame; all pointer input is gated on this.
#[derive(Resource, Debug)]
pub struct UiGate {
    /// `true` when the pointer is over an egui surface or outside the canvas.
    pub pointer_over_ui: bool,
    /// `true` when a text field has keyboard focus.
    pub wants_keyboard: bool,
    /// Canvas rect in egui points (used for diagnostics and future UI).
    pub canvas_rect: egui::Rect,
}

impl Default for UiGate {
    fn default() -> Self {
        Self {
            pointer_over_ui: true,
            wants_keyboard: false,
            canvas_rect: egui::Rect::NOTHING,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(items: &[&str]) -> Vec<String> {
        items.iter().map(|item| (*item).to_owned()).collect()
    }

    #[test]
    fn palette_argument_forms() {
        assert_eq!(
            palette_arg_from(args(&["voxpad", "--palette", "a.json"])),
            Some(PathBuf::from("a.json"))
        );
        assert_eq!(
            palette_arg_from(args(&["voxpad", "--palette=b.json"])),
            Some(PathBuf::from("b.json"))
        );
        assert_eq!(
            palette_arg_from(args(&["voxpad", "-p", "c.json"])),
            Some(PathBuf::from("c.json"))
        );
        assert_eq!(palette_arg_from(args(&["voxpad"])), None);
        assert_eq!(palette_arg_from(args(&["voxpad", "--palette="])), None);
    }

    #[test]
    fn palette_search_order_and_dedup() {
        let cwd = Path::new("/work");
        let exe = Path::new("/opt/voxpad");
        let config = Path::new("/home/u/.config");
        let paths = palette_search_paths(Some(cwd), Some(exe), Some(config));
        assert_eq!(paths[0], PathBuf::from("/work/palette.json"));
        assert_eq!(paths[1], PathBuf::from("/work/voxpad_palette.json"));
        assert_eq!(paths[2], PathBuf::from("/opt/voxpad/palette.json"));
        assert_eq!(paths[4], PathBuf::from("/home/u/.config/voxpad/palette.json"));
        assert_eq!(paths.len(), 6);

        // The same directory twice produces no duplicate candidates.
        let deduped = palette_search_paths(Some(cwd), Some(cwd), None);
        assert_eq!(deduped.len(), 2);

        // Missing locations are simply skipped.
        let only_cwd = palette_search_paths(Some(cwd), None, None);
        assert_eq!(only_cwd.len(), 2);
    }
}
