//! Shared editor state. All mutation of the document goes through
//! `voxpad-core`; this file only holds the app-side selection/tool state.

use bevy::prelude::*;
use bevy_egui::egui;
use voxpad_core::grid::LayerStack;
use voxpad_core::history::History;
use voxpad_core::light::{Light, LIGHT_MAX};
use voxpad_core::mirror::Mirror;
use voxpad_core::palette::{load_palette, demo_palette, Palette};
use voxpad_core::sculpt::{SculptMode, SculptParams};
use voxpad_core::select::{AabbSel, Mask};
use voxpad_core::shapes::ShapeKind;
use voxpad_core::picking::Hit;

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
            Tool::Sculpt => "Build, cut, smooth, crease or grab voxels with an integer brush radius.",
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
    pub selection: Option<AabbSel>,
    pub mask: Mask,
    pub project_name: String,
    pub project_path: String,
    pub palette_path: String,
    pub pack_path: String,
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
    pub select_anchor: Option<(IVec3, usize)>,
    pub move_anchor: Option<(IVec3, AabbSel)>,
    pub extrude_anchor: Option<(IVec3, IVec3)>,
    pub extrude_region: Vec<IVec3>,
    pub extrude_distance: i32,
    /// Screen-space displacement of one voxel along the captured face normal.
    pub extrude_screen_step: Vec2,
    pub extrude_start_cursor: Vec2,
    pub sculpt_anchor: Option<IVec3>,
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
            sculpt_mode: SculptMode::BuildUp,
            sculpt_params: SculptParams::default(),
            selection: None,
            mask: Mask::default(),
            project_name: "Untitled".to_owned(),
            project_path: "stamp.voxpad".to_owned(),
            palette_path: "palette.json".to_owned(),
            pack_path: "stamp.vxsp".to_owned(),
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
            select_anchor: None,
            move_anchor: None,
            extrude_anchor: None,
            extrude_region: Vec::new(),
            extrude_distance: 0,
            extrude_screen_step: Vec2::ZERO,
            extrude_start_cursor: Vec2::ZERO,
            sculpt_anchor: None,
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

pub fn setup_editor(mut commands: Commands) {
    let path = "palette.json";
    let (palette, source) = match load_palette(std::path::Path::new(path)) {
        Ok(palette) => (
            palette,
            format!("Loaded {path} ({} materials)", path),
        ),
        Err(_) => (
            demo_palette(),
            "No palette.json found — using the built-in demo palette".to_owned(),
        ),
    };
    let mut editor = Editor::new(palette, source);
    editor.status.info(editor.palette_source.clone());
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
