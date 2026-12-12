//! Plain egui chrome. The floating tool dock is the primary tool surface;
//! the left inspector keeps document/file/palette/stamp controls and the
//! right panel keeps the mini-viewport, stats and layers.

use crate::camera::{camera_pose, FrameRequest};
use crate::gizmo::GizmoState;
use crate::miniview::MiniView;
use crate::ops;
use crate::render::RenderState;
use crate::file_dialog::{DialogMode, FileAction};
use crate::state::{Editor, MaskMode, Tool, UiGate};
use bevy::prelude::*;
use bevy_egui::{egui, EguiContexts};
use bevy_panorbit_camera::PanOrbitCamera;
use voxpad_core::pack::{
    FLAG_NO_COLLISION, FLAG_REQUIRES_GROUND_SUPPORT, FLAG_ROTATABLE,
};
use voxpad_core::project::CameraPose;
use voxpad_core::light::LIGHT_MAX;
use voxpad_core::sculpt::SculptMode;
use voxpad_core::select::AabbSel;
use voxpad_core::shapes::ShapeKind;

struct SwatchInfo {
    slot: u8,
    id: String,
    identifier: u8,
    phase: String,
    ramp: Vec<[u8; 3]>,
}

fn swatch(ui: &mut egui::Ui, info: &SwatchInfo, selected: bool) -> bool {
    let size = egui::vec2(26.0, 26.0);
    let (rect, response) = ui.allocate_exact_size(size, egui::Sense::click());
    let painter = ui.painter();
    let stops = info.ramp.len().max(1);
    for (index, &[r, g, b]) in info.ramp.iter().enumerate() {
        let t0 = index as f32 / stops as f32;
        let t1 = (index + 1) as f32 / stops as f32;
        let strip = egui::Rect::from_min_max(
            egui::pos2(rect.left(), rect.top() + rect.height() * t0),
            egui::pos2(rect.right(), rect.top() + rect.height() * t1),
        );
        painter.rect_filled(strip, 0.0, egui::Color32::from_rgb(r, g, b));
    }
    painter.rect_stroke(
        rect,
        egui::CornerRadius::same(2),
        egui::Stroke::new(
            if selected { 2.0 } else { 1.0 },
            if selected {
                egui::Color32::WHITE
            } else {
                egui::Color32::from_black_alpha(160)
            },
        ),
        egui::StrokeKind::Inside,
    );
    response
        .on_hover_text(format!(
            "{}  (id {})\nphase {}",
            info.id, info.identifier, info.phase
        ))
        .clicked()
}

fn toggle_flag(flags: &mut u8, flag: u8, enabled: bool) {
    if enabled {
        *flags |= flag;
    } else {
        *flags &= !flag;
    }
}

fn info(ui: &mut egui::Ui, text: &str, tip: &str) {
    ui.label(text).on_hover_text(tip);
}

fn selection_size(editor: &Editor) -> Option<(usize, i32, i32, i32)> {
    editor.selection.as_ref().map(|selection| {
        let bounds = selection.bounds().unwrap_or(AabbSel {
            min: IVec3::ZERO,
            max: IVec3::ZERO,
        });
        (
            selection.len(),
            bounds.max.x - bounds.min.x + 1,
            bounds.max.y - bounds.min.y + 1,
            bounds.max.z - bounds.min.z + 1,
        )
    })
}

fn face_readout(faces: &[bool; 6]) -> String {
    let mut parts = Vec::new();
    if faces[2] {
        parts.push("Top");
    }
    if faces[3] {
        parts.push("Bottom");
    }
    if faces[4] {
        parts.push("Front");
    }
    if faces[5] {
        parts.push("Back");
    }
    if faces[0] {
        parts.push("Right");
    }
    if faces[1] {
        parts.push("Left");
    }
    parts.join(" · ")
}

fn tool_options(ui: &mut egui::Ui, editor: &mut Editor, tool: Tool) {
    match tool {
        Tool::Brush => {
            ui.add(egui::Slider::new(&mut editor.brush_radius, 1..=16).text("size"))
                .on_hover_text("Voxel brush size. 1 = exactly one voxel; larger sizes use a discrete sphere.");
            ui.label("Shift-click draws a line from the last brush position.")
                .on_hover_text("The line is part of the same stroke.");
        }
        Tool::Eraser => {
            ui.add(egui::Slider::new(&mut editor.brush_radius, 1..=16).text("size"))
                .on_hover_text("Eraser sphere size on the active layer.");
        }
        Tool::Paint => {
            ui.add(egui::Slider::new(&mut editor.brush_radius, 1..=16).text("size"))
                .on_hover_text("Recolour solid voxels within this radius.");
            ui.label("Double-click floods the connected same-material region.")
                .on_hover_text("Flood paint is one history entry.");
        }
        Tool::Eyedropper => {
            info(
                ui,
                "Click a voxel to pick its material.",
                "Hold Alt anywhere to temporarily use the eyedropper; release Alt to return to the previous tool.",
            );
        }
        Tool::Line => {
            info(
                ui,
                "Click start, then click end.",
                "Draws a contiguous 3D Bresenham line of the active material, mirrored if enabled.",
            );
        }
        Tool::Shape => {
            ui.horizontal_wrapped(|ui| {
                for kind in ShapeKind::ALL {
                    ui.selectable_value(&mut editor.shape_kind, kind, kind.label())
                        .on_hover_text(match kind {
                            ShapeKind::Cube => "Filled box between the drag corners.",
                            ShapeKind::Sphere => "Filled ellipsoid inscribed in the drag box.",
                            ShapeKind::Rect => "One-voxel-thick rectangle on the hit face plane.",
                            ShapeKind::Ellipse => "One-voxel-thick ellipse on the hit face plane.",
                        });
                }
            });
            info(
                ui,
                "Drag out, release to apply.",
                "Hold Shift to lock all three drag extents to the largest one.",
            );
        }
        Tool::Sculpt => {
            ui.horizontal_wrapped(|ui| {
                for mode in SculptMode::ALL {
                    ui.selectable_value(&mut editor.sculpt_mode, mode, mode.label())
                        .on_hover_text(mode.description());
                }
            });
            if editor.sculpt_mode != SculptMode::Bisect {
                editor.cancel_bisect();
            }
            ui.add(egui::Slider::new(&mut editor.sculpt_params.radius, 1..=32).text("radius"))
                .on_hover_text("Sculpt brush radius in voxels (discrete integer sphere).");
            ui.add(
                egui::Slider::new(&mut editor.sculpt_params.strength, 0.0..=1.0)
                    .text("strength"),
            )
            .on_hover_text(
                "Scales clay height, smoothing thresholds, crease depth, grab displacement and flatten.",
            );
            if editor.sculpt_mode == SculptMode::Bisect {
                ui.horizontal(|ui| {
                    ui.label("Discard:");
                    ui.selectable_value(&mut editor.bisect.discard_right, false, "Left")
                        .on_hover_text("Remove the left side of the screen line.");
                    ui.selectable_value(&mut editor.bisect.discard_right, true, "Right")
                        .on_hover_text("Remove the right side of the screen line.");
                });
                ui.checkbox(&mut editor.bisect.cap, "Cap cut")
                    .on_hover_text("Seal the keep-side wound with one voxel of the active material.");
                info(
                    ui,
                    "Click to lock the pivot, move to aim, click again to cut.",
                    "The screen line is extruded along the view direction. RMB or Esc unlocks the pivot.",
                );
            } else {
                info(
                    ui,
                    "Drag to sculpt. Masks gate every write.",
                    "One history entry per stroke; 1..6 switch modes.",
                );
            }
        }
        Tool::Select => {
            if let Some((cells, x, y, z)) = selection_size(editor) {
                ui.label(format!("{cells} cells · {x} × {y} × {z}"))
                    .on_hover_text("Exact selected cell count; the dimensions are the tight bounds.");
            } else {
                ui.label("no selection");
            }
            if ui
                .button("Clear selection (Ctrl+D)")
                .on_hover_text("Remove the selection. The model is untouched.")
                .clicked()
            {
                editor.clear_selection();
            }
            info(
                ui,
                "Drag a face to box-select. Shift adds, Ctrl removes.",
                "Double-click a voxel to flood-select its connected region exactly (Shift adds, Ctrl removes).",
            );
        }
        Tool::Mask => {
            ui.horizontal_wrapped(|ui| {
                let mut mode = editor.mask_mode;
                ui.selectable_value(&mut mode, MaskMode::Brush, MaskMode::Brush.label())
                    .on_hover_text("Paint a dense sphere of allowed cells along the cursor.");
                ui.selectable_value(&mut mode, MaskMode::Box, MaskMode::Box.label())
                    .on_hover_text("Drag out a box on the model; it becomes the allowed region (expanded one cell for safety).");
                if mode != editor.mask_mode {
                    editor.mask_mode = mode;
                    editor.mask_anchor = None;
                    editor.mask_preview = None;
                }
            });
            if editor.mask_mode == MaskMode::Brush {
                ui.add(egui::Slider::new(&mut editor.mask_radius, 1..=16).text("mask size"))
                    .on_hover_text("Mask brush size. 1 = one cell; larger sizes paint a discrete sphere of allowed cells.");
            }
            ui.label(format!("mask: {} cells", editor.mask.len()));
            if ui
                .button("Clear mask")
                .on_hover_text("An empty mask means no restriction: every edit is allowed.")
                .clicked()
            {
                editor.mask.clear();
                editor.mask_anchor = None;
                editor.mask_preview = None;
            }
            if editor.mask_mode == MaskMode::Box {
                info(
                    ui,
                    "Drag a box over the model.",
                    "Shift-drag removes that box from the mask. The region is expanded one voxel so brushes can paint at the surface.",
                );
            } else {
                info(
                    ui,
                    "Shift-drag erases mask cells.",
                    "Double-click floods a connected mask region. Masks gate editing only and are never exported.",
                );
            }
        }
        Tool::Move => {
            if let Some((cells, x, y, z)) = selection_size(editor) {
                ui.label(format!("{cells} cells · {x} × {y} × {z}"));
            } else {
                ui.label("no selection");
            }
            info(
                ui,
                "Drag inside the selection.",
                "Arrow keys nudge: ←/→ X, ↑/↓ Z, Shift+↑/↓ Y.",
            );
        }
        Tool::Extrude => {
            info(
                ui,
                "Aim at a face and drag along its normal.",
                "No selection or mask is required. The connected same-material face region is pulled outward (or carved inward). The whole gesture is one undo entry.",
            );
            if !editor.extrude_region.is_empty() {
                ui.label(format!(
                    "face region: {} cells · drag {}",
                    editor.extrude_region.len(),
                    editor.extrude_distance
                ));
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
pub fn ui_system(
    mut contexts: EguiContexts,
    mut editor: ResMut<Editor>,
    mut gate: ResMut<UiGate>,
    mini: Res<MiniView>,
    gizmo: Res<GizmoState>,
    mut render: ResMut<RenderState>,
    mut frame: ResMut<FrameRequest>,
    cameras: Query<(&PanOrbitCamera, &GlobalTransform)>,
    mut file_dialog: ResMut<crate::file_dialog::FileDialog>,
) -> Result {
    let texture_id = contexts.image_id(&mini.image);
    let Ok(ctx) = contexts.ctx_mut() else {
        return Ok(());
    };

    let pose: Option<CameraPose> = cameras
        .single()
        .ok()
        .map(|(camera, transform)| camera_pose(camera, transform));

    let editor = &mut *editor;

    // ---- Top pill ------------------------------------------------------
    egui::Area::new(egui::Id::new("voxpad-top-pill"))
        .anchor(egui::Align2::CENTER_TOP, egui::vec2(0.0, 10.0))
        .show(ctx, |ui| {
            egui::Frame::popup(ui.style())
                .corner_radius(egui::CornerRadius::same(12))
                .inner_margin(egui::Margin::same(6))
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.label(egui::RichText::new("voxpad").strong());
                        ui.separator();
                        if ui
                            .button("New")
                            .on_hover_text("Start a new empty project at the volume size in the inspector.")
                            .clicked()
                        {
                            ops::new_project(editor, &mut render, &mut frame);
                        }
                        if ui
                            .button("Save")
                            .on_hover_text("Atomically write the .voxpad project (Ctrl+S).")
                            .clicked()
                        {
                            ops::save_project(editor, pose);
                        }
                        if ui
                            .button("Load")
                            .on_hover_text("Load the .voxpad project and re-resolve material ids against the current palette (Ctrl+O).")
                            .clicked()
                        {
                            ops::load_project(editor, &mut render, &mut frame);
                        }
                        if ui
                            .button("Export pack")
                            .on_hover_text("Validate and atomically write the VXSP v1 stamp pack (Ctrl+E).")
                            .clicked()
                        {
                            ops::export_pack(editor);
                        }
                        if ui
                            .button("Validate")
                            .on_hover_text("Read the pack back through the exporter's fail-closed reader.")
                            .clicked()
                        {
                            ops::validate_pack(editor);
                        }
                    });
                });
        });

    // ---- Left inspector -------------------------------------------------
    let mut root = egui::Ui::new(
        ctx.clone(),
        egui::Id::new("voxpad-window-root"),
        egui::UiBuilder::new()
            .layer_id(egui::LayerId::background())
            .max_rect(ctx.content_rect()),
    );
    egui::Panel::left("voxpad-inspector")
        .resizable(true)
        .default_size(310.0)
        .min_size(250.0)
        .show(&mut root, |ui| {
            egui::ScrollArea::vertical().show(ui, |ui| {
                ui.heading("voxpad")
                    .on_hover_text("Micro-voxel stamp editor for Voxterra. The exported VXSP pack is the only interface to the game.");
                ui.label(
                    egui::RichText::new("micro-voxel stamp editor")
                        .small()
                        .color(egui::Color32::GRAY),
                );

                ui.separator();
                ui.heading("Files")
                    .on_hover_text("Native project, game palette and exported stamp-pack paths.");
                let file_name = |path: &str| {
                    std::path::Path::new(path)
                        .file_name()
                        .map(|name| name.to_string_lossy().into_owned())
                        .unwrap_or_else(|| path.to_owned())
                };
                info(ui, "Project (.voxpad)", "Tagged-section native project. Saves are atomic and byte-deterministic.");
                ui.horizontal(|ui| {
                    ui.add(
                        egui::TextEdit::singleline(&mut editor.project_path)
                            .desired_width((ui.available_width() - 34.0).max(80.0)),
                    );
                    if ui
                        .button("…")
                        .on_hover_text("Browse: load a project or save as a new one.")
                        .clicked()
                    {
                        file_dialog.open_with(DialogMode::Project, &editor.project_path);
                    }
                });
                if !editor.recent_projects.is_empty() {
                    let mut load_project: Option<String> = None;
                    ui.horizontal(|ui| {
                        ui.label("Recent:");
                        egui::ComboBox::from_id_salt("recent-projects")
                            .selected_text(file_name(&editor.project_path))
                            .width(220.0)
                            .show_ui(ui, |ui| {
                                for path in editor.recent_projects.clone() {
                                    if ui
                                        .selectable_label(false, file_name(&path))
                                        .on_hover_text(path.clone())
                                        .clicked()
                                    {
                                        load_project = Some(path);
                                    }
                                }
                            });
                    });
                    if let Some(path) = load_project {
                        editor.project_path = path;
                        ops::load_project(editor, &mut render, &mut frame);
                    }
                }

                info(ui, "Palette (palette.json)", "Read-only material menu exported by the game. IDs are opaque bytes and are re-resolved on load.");
                ui.horizontal(|ui| {
                    ui.add(
                        egui::TextEdit::singleline(&mut editor.palette_path)
                            .desired_width((ui.available_width() - 34.0).max(80.0)),
                    );
                    if ui
                        .button("…")
                        .on_hover_text("Browse for palette.json. Chosen palettes are copied into ~/.config/voxpad/palettes.")
                        .clicked()
                    {
                        file_dialog.open_with(DialogMode::Palette, &editor.palette_path);
                    }
                });
                let library = voxpad_core::config::palette_library();
                if !library.is_empty() {
                    let mut palettes: Vec<String> = editor.recent_palettes.clone();
                    for path in &library {
                        let path = path.display().to_string();
                        if !palettes.contains(&path) {
                            palettes.push(path);
                        }
                    }
                    let mut load_palette: Option<String> = None;
                    ui.horizontal(|ui| {
                        ui.label("Library:");
                        egui::ComboBox::from_id_salt("palette-library")
                            .selected_text(file_name(&editor.palette_path))
                            .width(220.0)
                            .show_ui(ui, |ui| {
                                for path in palettes {
                                    if ui
                                        .selectable_label(false, file_name(&path))
                                        .on_hover_text(path.clone())
                                        .clicked()
                                    {
                                        load_palette = Some(path);
                                    }
                                }
                            });
                    });
                    if let Some(path) = load_palette {
                        editor.palette_path = path;
                        ops::load_palette_file(editor, &mut render);
                    }
                }

                info(ui, "Pack (.vxsp)", "The VXSP v1 stamp pack the game will load. Exported from the visible layer composite.");
                ui.horizontal(|ui| {
                    ui.add(
                        egui::TextEdit::singleline(&mut editor.pack_path)
                            .desired_width((ui.available_width() - 34.0).max(80.0)),
                    );
                    if ui
                        .button("…")
                        .on_hover_text("Browse for the pack destination.")
                        .clicked()
                    {
                        file_dialog.open_with(DialogMode::Pack, &editor.pack_path);
                    }
                });
                ui.horizontal_wrapped(|ui| {
                    if ui
                        .button("Save")
                        .on_hover_text("Save to the project path above (Ctrl+S).")
                        .clicked()
                    {
                        ops::save_project(editor, pose);
                    }
                    if ui
                        .button("Load")
                        .on_hover_text("Load the project path above (Ctrl+O).")
                        .clicked()
                    {
                        ops::load_project(editor, &mut render, &mut frame);
                    }
                    if ui
                        .button("Load palette")
                        .on_hover_text("Replace the working palette. Existing voxels keep their slots until you reload the project, which re-resolves ids.")
                        .clicked()
                    {
                        ops::load_palette_file(editor, &mut render);
                    }
                    if ui
                        .button("Export")
                        .on_hover_text("Write the pack path above (Ctrl+E).")
                        .clicked()
                    {
                        ops::export_pack(editor);
                    }
                });

                ui.separator();
                ui.heading("Palette")
                    .on_hover_text("Material slots mirror the game palette file order. Air is hidden and never paintable.");
                ui.label(format!(
                    "materials: {} of 255",
                    editor.palette.paintable_count()
                ))
                .on_hover_text("Non-air material budget. The game palette may define at most 255 paintable materials.");
                let note = editor.palette.note().to_owned();
                ui.horizontal(|ui| {
                    ui.label(
                        egui::RichText::new(format!("source: {}", editor.palette_source))
                            .small()
                            .color(egui::Color32::GRAY),
                    )
                    .on_hover_text(if note.is_empty() {
                        "Palette source. IDs are authoritative; preview colours are scaffolding.".to_owned()
                    } else {
                        note
                    });
                });
                let material_infos: Vec<SwatchInfo> = editor
                    .palette
                    .materials()
                    .iter()
                    .enumerate()
                    .filter(|(_, material)| material.identifier != 0)
                    .map(|(index, material)| SwatchInfo {
                        slot: index as u8,
                        id: material.id.clone(),
                        identifier: material.identifier,
                        phase: format!("{:?}", material.phase),
                        ramp: material.ramp.clone(),
                    })
                    .collect();
                ui.horizontal_wrapped(|ui| {
                    for info in &material_infos {
                        if swatch(ui, info, editor.material_slot == info.slot) {
                            editor.material_slot = info.slot;
                            editor.status.info(format!("Material: {}", info.id));
                        }
                    }
                });

                ui.separator();
                ui.heading("Mirror & preview")
                    .on_hover_text("Mirror replicates every edit across the working-volume centre planes. Preview shading is viewport-only.");
                ui.horizontal(|ui| {
                    ui.checkbox(&mut editor.mirror.x, "X")
                        .on_hover_text("Mirror across the YZ centre plane.");
                    ui.checkbox(&mut editor.mirror.y, "Y")
                        .on_hover_text("Mirror across the XZ centre plane.");
                    ui.checkbox(&mut editor.mirror.z, "Z")
                        .on_hover_text("Mirror across the XY centre plane.");
                });
                if ui
                    .checkbox(&mut editor.lighting, "Light preview (per-face shading)")
                    .on_hover_text("Preview-only illumination from the palette ramp plus the lights below. Never written to projects' voxels or to packs; off = flat unlit swatch colours.")
                    .changed()
                {
                    render.rebuild_all = true;
                }
                ui.checkbox(&mut editor.show_player_scale, "Player scale (16 × 32 × 8)")
                    .on_hover_text("2 m player stand-in beside the volume: 16 wide × 32 tall × 8 deep voxels. Fixed world size for every workspace volume; chrome only, never exported.");
                if ui
                    .button("Frame volume (F)")
                    .on_hover_text("Fit the camera to the visible composite.")
                    .clicked()
                {
                    frame.pending = true;
                    frame.pose = None;
                }

                ui.separator();
                ui.heading("Lights")
                    .on_hover_text("Preview-only lights. The voxels shade themselves through their palette ramp; lights are stored in the project but never in the stamp pack.");
                let focus = pose.map_or([32.0, 32.0, 32.0], |camera| camera.target);
                let mut light_changed = false;
                let mut light_dragging = false;
                if ui
                    .button("Add light at focus")
                    .on_hover_text("Add a light at the camera focus (maximum 8 per project).")
                    .clicked()
                {
                    match crate::lights::add_light_at_focus(editor, focus) {
                        Ok(id) => {
                            editor.status.info(format!("Added light #{id} at focus"));
                            editor.lighting = true;
                            light_changed = true;
                        }
                        Err(message) => editor.status.error(message),
                    }
                }
                ui.label(format!("lights: {} of {}", editor.lights.len(), LIGHT_MAX))
                    .on_hover_text("Lights are preview-only and capped at LIGHT_MAX = 8.");
                ui.label(
                    egui::RichText::new("Viewport: drag the gold cube to slide; drag a coloured arrow to move along X/Y/Z.")
                        .small()
                        .weak(),
                )
                .on_hover_text("Light chrome draws on top of the model, so it stays visible and draggable even when the light is inside geometry.");
                let mut remove_light: Option<u8> = None;
                let mut index = 0;
                let mut count = editor.lights.len();
                while index < count {
                    let light = &mut editor.lights[index];
                    let id = light.id;
                    ui.push_id(("voxpad-light", id), |ui| {
                        ui.horizontal(|ui| {
                            if ui
                                .checkbox(&mut light.enabled, "on")
                                .on_hover_text("Include this light in the preview.")
                                .changed()
                            {
                                light_changed = true;
                            }
                            let color = ui
                                .color_edit_button_srgb(&mut light.tint)
                                .on_hover_text("Light tint. Tint is preview-only.");
                            if color.changed() {
                                light_changed = true;
                            }
                            light_dragging |= color.dragged();
                            ui.label(format!("#{id}"));
                            if ui
                                .small_button("Del")
                                .on_hover_text("Delete this light.")
                                .clicked()
                            {
                                remove_light = Some(id);
                            }
                        });
                        ui.horizontal(|ui| {
                            for (axis, label) in ["x", "y", "z"].iter().enumerate() {
                                ui.label(*label);
                                let response = ui.add(
                                    egui::DragValue::new(&mut light.position[axis])
                                        .speed(0.1)
                                        .range(-1024.0..=1024.0),
                                );
                                if response.changed() {
                                    light_changed = true;
                                }
                                light_dragging |= response.dragged();
                            }
                        });
                        let intensity = ui.add(
                            egui::Slider::new(&mut light.intensity, 0.0..=4.0).text("intensity"),
                        );
                        if intensity.changed() {
                            light_changed = true;
                        }
                        light_dragging |= intensity.dragged();
                        let radius = ui.add(
                            egui::Slider::new(&mut light.radius, 1.0..=128.0).text("radius"),
                        );
                        if radius.changed() {
                            light_changed = true;
                        }
                        light_dragging |= radius.dragged();
                    });
                    if remove_light == Some(id) {
                        editor.lights.remove(index);
                        count = editor.lights.len();
                        light_changed = true;
                    } else {
                        index += 1;
                    }
                }
                if light_changed {
                    render.relight_pending = true;
                }
                if light_dragging || editor.dragging_any_light() {
                    render.relight_dragging = true;
                } else if render.relight_dragging {
                    render.relight_dragging = false;
                    render.relight_pending = true;
                }

                ui.separator();
                ui.heading("Stamp")
                    .on_hover_text("Name, anchor and placement flags written into the exported stamp record.");
                info(ui, "Name", "Stamp name. Sanitised to ASCII alphanumerics, spaces, '_' and '-' on export.");
                ui.add(
                    egui::TextEdit::singleline(&mut editor.project_name)
                        .desired_width(f32::INFINITY),
                );
                info(
                    ui,
                    &format!(
                        "anchor (local): ({}, {}, {})",
                        editor.anchor[0], editor.anchor[1], editor.anchor[2]
                    ),
                    "Anchor is in the stamp's local frame: (0,0,0) is the tight bounds minimum. It must lie inside bounds.",
                );
                if ui
                    .button("Set anchor from cursor")
                    .on_hover_text("Capture the current hovered cell as the stamp anchor, clamped to the visible tight bounds.")
                    .clicked()
                {
                    ops::set_anchor_from_hit(editor);
                }
                let mut rotatable = editor.placement_flags & FLAG_ROTATABLE != 0;
                if ui
                    .checkbox(&mut rotatable, "Rotatable")
                    .on_hover_text("The game generator may rotate this stamp when placing it.")
                    .changed()
                {
                    toggle_flag(&mut editor.placement_flags, FLAG_ROTATABLE, rotatable);
                }
                let mut needs_ground = editor.placement_flags & FLAG_REQUIRES_GROUND_SUPPORT != 0;
                if ui
                    .checkbox(&mut needs_ground, "Requires ground support")
                    .on_hover_text("The generator must place this stamp on solid ground.")
                    .changed()
                {
                    toggle_flag(
                        &mut editor.placement_flags,
                        FLAG_REQUIRES_GROUND_SUPPORT,
                        needs_ground,
                    );
                }
                let mut no_collision = editor.placement_flags & FLAG_NO_COLLISION != 0;
                if ui
                    .checkbox(&mut no_collision, "No collision")
                    .on_hover_text("Placed instances of this stamp do not collide with players.")
                    .changed()
                {
                    toggle_flag(&mut editor.placement_flags, FLAG_NO_COLLISION, no_collision);
                }

                ui.separator();
                ui.heading("Volume")
                    .on_hover_text("Working volume for a new project. All dimensions are chunk-aligned and equal per axis here.");
                ui.horizontal_wrapped(|ui| {
                    for dim in [32u16, 64, 128, 256, 512] {
                        ui.selectable_value(&mut editor.new_dims, dim, format!("{dim}³"))
                            .on_hover_text(format!("New project working volume: {dim} × {dim} × {dim} voxels."));
                    }
                });
                if ui
                    .button("New project (discards current)")
                    .on_hover_text("Reset layers, history, selection and mask. Save first if needed.")
                    .clicked()
                {
                    ops::new_project(editor, &mut render, &mut frame);
                }
                ui.label(format!("current: {:?}", editor.layers.dims()))
                    .on_hover_text("Current project dimensions (all axes chunk-aligned).");

                if editor.error_detail.is_some() || editor.light_notice.is_some() {
                    ui.separator();
                    egui::CollapsingHeader::new("Problems")
                        .default_open(true)
                        .show(ui, |ui| {
                            if let Some(notice) = editor.light_notice.clone() {
                                ui.label(
                                    egui::RichText::new(notice)
                                        .color(egui::Color32::from_rgb(255, 190, 100)),
                                );
                            }
                            if let Some(detail) = editor.error_detail.clone() {
                                egui::ScrollArea::vertical()
                                    .max_height(180.0)
                                    .show(ui, |ui| {
                                        ui.label(detail);
                                    });
                            }
                            if ui.button("Dismiss").clicked() {
                                editor.clear_error();
                                editor.light_notice = None;
                            }
                        });
                }
            });
        });

    // ---- Right panel: mini-viewport, stats, layers ----------------------
    egui::Panel::right("voxpad-right")
        .resizable(true)
        .default_size(330.0)
        .min_size(240.0)
        .show(&mut root, |ui| {
            egui::ScrollArea::vertical().show(ui, |ui| {
                ui.heading("Mini-viewport")
                    .on_hover_text("Offscreen hero-angle preview. It re-renders only on dirty frames.");
                if let Some(texture) = texture_id {
                    let width = ui.available_width().min(300.0);
                    ui.add(egui::Image::new(egui::load::SizedTexture::new(
                        texture,
                        egui::vec2(width, width),
                    )));
                } else {
                    ui.label("offscreen texture not ready");
                }
                ui.label(
                    egui::RichText::new("fixed hero angle · re-renders on edits only")
                        .small()
                        .color(egui::Color32::GRAY),
                )
                .on_hover_text("The mini-viewport camera is only active for a few frames after a mesh change.");

                let voxels: usize = editor
                    .layers
                    .layers
                    .iter()
                    .map(|layer| layer.grid.count())
                    .sum();
                ui.label(format!(
                    "layers {} · voxels {} · mask {}",
                    editor.layers.layers.len(),
                    voxels,
                    editor.mask.len()
                ))
                .on_hover_text("Total voxels across all layers; mask is the current edit allow-list size.");
                if let Some((cells, x, y, z)) = selection_size(editor) {
                    ui.label(format!("selection {cells} cells · {x} × {y} × {z}"));
                } else {
                    ui.label("no selection");
                }
                ui.label(format!(
                    "undo {} · redo {}",
                    editor.history.undo_len(),
                    editor.history.redo_len()
                ))
                .on_hover_text("Stroke-based history, capped at 200 entries.");
                if let Some(material) = editor.palette.material(editor.material_slot) {
                    ui.label(format!("active material: {}", material.id));
                }

                ui.separator();
                ui.heading("Layers")
                    .on_hover_text("Composite rule: per cell, the topmost visible non-empty layer wins for render and export. Delete/reorder/merge clear undo because layer indices shift.");
                let layer_count = editor.layers.layers.len();
                let active = editor.layers.active_index();
                for index in (0..layer_count).rev() {
                    let name = editor.layers.layers[index].name.clone();
                    let mut visible = editor.layers.layers[index].visible;
                    let mut structural = false;
                    ui.horizontal(|ui| {
                        if ui
                            .checkbox(&mut visible, "")
                            .on_hover_text("Include this layer in the visible composite and export.")
                            .changed()
                        {
                            editor.layers.layers[index].visible = visible;
                            render.rebuild_all = true;
                        }
                        if ui
                            .selectable_label(index == active, format!("{index}: {name}"))
                            .on_hover_text("Make this the active editing layer.")
                            .clicked()
                        {
                            editor.layers.active = index;
                        }
                        if ui
                            .small_button("↑")
                            .on_hover_text("Move layer up (toward the top of the stack).")
                            .clicked()
                        {
                            editor.layers.move_layer(index, 1);
                            structural = true;
                        }
                        if ui
                            .small_button("↓")
                            .on_hover_text("Move layer down.")
                            .clicked()
                        {
                            editor.layers.move_layer(index, -1);
                            structural = true;
                        }
                        if ui
                            .small_button("Merge")
                            .on_hover_text("Merge this layer down into the layer below; upper non-empty cells win.")
                            .clicked()
                        {
                            editor.layers.merge_down(index);
                            structural = true;
                        }
                        if ui
                            .small_button("Del")
                            .on_hover_text("Delete this layer. The last remaining layer cannot be deleted.")
                            .clicked()
                        {
                            editor.layers.remove_layer(index);
                            structural = true;
                        }
                    });
                    if structural {
                        editor.history.clear();
                        render.rebuild_all = true;
                    }
                }
                if ui
                    .button("Add layer")
                    .on_hover_text("Append an empty layer above the stack and make it active.")
                    .clicked()
                {
                    if editor.layers.layers.len() >= voxpad_core::grid::LAYER_MAX {
                        editor.status.error(format!(
                            "Layer cap reached ({} layers max).",
                            voxpad_core::grid::LAYER_MAX
                        ));
                    } else {
                        let name = editor.layers.next_layer_name();
                        editor.layers.add_layer(name);
                    }
                }
                ui.horizontal(|ui| {
                    ui.label("Active name")
                        .on_hover_text("Rename the active layer. Names are saved in the LAYR section.");
                    let name = &mut editor.layers.active_layer_mut().name;
                    ui.add(egui::TextEdit::singleline(name).desired_width(150.0));
                });
            });
        });

    // The canvas is whatever remains after the two side panels.
    let canvas = root.available_rect_before_wrap();

    // ---- Floating tool dock (primary tool surface, draggable) -----------
    egui::Window::new("Tool dock")
        .id(egui::Id::new("voxpad-tool-dock"))
        .default_pos(egui::pos2(
            canvas.right() - 235.0,
            (canvas.top() + 170.0).min((canvas.bottom() - 220.0).max(canvas.top() + 20.0)),
        ))
        .default_width(200.0)
        .resizable(false)
        .collapsible(false)
        .show(ctx, |ui| {
            egui::ScrollArea::vertical().max_height(560.0).show(ui, |ui| {
                for tool in Tool::ALL {
                    let expanded = editor.expanded_tool == Some(tool);
                    ui.horizontal(|ui| {
                        let arrow = if expanded { "−" } else { "+" };
                        if ui
                            .small_button(arrow)
                            .on_hover_text("Show or hide this tool's options.")
                            .clicked()
                        {
                            editor.expanded_tool = if expanded { None } else { Some(tool) };
                        }
                        let label = format!("{} ({})", tool.label(), tool.shortcut());
                        if ui
                            .selectable_label(editor.tool == tool, label)
                            .on_hover_text(tool.description())
                            .clicked()
                        {
                            editor.set_tool(tool);
                            editor.expanded_tool = Some(tool);
                        }
                    });
                    if expanded {
                        ui.indent(egui::Id::new(("voxpad-tool-options", tool.label())), |ui| {
                            tool_options(ui, editor, tool);
                        });
                        ui.add_space(2.0);
                    }
                }

                ui.separator();
                ui.horizontal(|ui| {
                    if ui
                        .button(format!("Undo ({})", editor.history.undo_len()))
                        .on_hover_text("Undo the last stroke (Ctrl+Z).")
                        .clicked()
                    {
                        crate::tools::undo_once(editor);
                    }
                    if ui
                        .button(format!("Redo ({})", editor.history.redo_len()))
                        .on_hover_text("Redo the last undone stroke (Ctrl+Y or Ctrl+Shift+Z).")
                        .clicked()
                    {
                        crate::tools::redo_once(editor);
                    }
                });
            });
        });

    // ---- View-cube hover readout ---------------------------------------
    if let Some(rect) = gizmo.rect {
        let label = face_readout(&gizmo.hover_faces);
        if !label.is_empty() {
            egui::Area::new(egui::Id::new("voxpad-view-cube-readout"))
                .fixed_pos(egui::pos2(rect.center().x, rect.max.y + 6.0))
                .interactable(false)
                .show(ctx, |ui| {
                    egui::Frame::popup(ui.style())
                        .corner_radius(egui::CornerRadius::same(8))
                        .inner_margin(egui::Margin::same(5))
                        .show(ui, |ui| {
                            ui.label(
                                egui::RichText::new(format!("view: {label}"))
                                    .small()
                                    .strong(),
                            );
                        });
                });
        }
    }

    // ---- Status ---------------------------------------------------------
    egui::Area::new(egui::Id::new("voxpad-status"))
        .anchor(egui::Align2::LEFT_BOTTOM, egui::vec2(canvas.left() + 12.0, -12.0))
        .show(ctx, |ui| {
            egui::Frame::popup(ui.style())
                .inner_margin(egui::Margin::same(6))
                .show(ui, |ui| {
                    ui.set_max_width((canvas.width() - 24.0).max(200.0));
                    ui.label(
                        egui::RichText::new(&editor.status.text).color(if editor.status.error {
                            egui::Color32::from_rgb(255, 120, 110)
                        } else {
                            egui::Color32::from_rgb(200, 205, 215)
                        }),
                    );
                });
        });

    if let Some((action, path)) = crate::file_dialog::draw_file_dialog(ctx, &mut file_dialog) {
        let path = path.display().to_string();
        let success = match action {
            FileAction::LoadProject => {
                editor.project_path = path;
                ops::load_project(editor, &mut render, &mut frame)
            }
            FileAction::SaveProject => {
                editor.project_path = path;
                ops::save_project(editor, pose)
            }
            FileAction::SavePack => {
                editor.pack_path = path;
                ops::export_pack(editor)
            }
            FileAction::LoadPalette => {
                editor.palette_path = path;
                ops::load_palette_file(editor, &mut render)
            }
        };
        if success {
            file_dialog.close();
        }
    }

    // ---- Canvas input gate ---------------------------------------------
    gate.canvas_rect = canvas;
    let pointer = ctx.input(|input| input.pointer.interact_pos());
    gate.pointer_over_ui = file_dialog.is_open()
        || ctx.is_pointer_over_egui()
        || pointer.is_none_or(|point| !canvas.contains(point));
    gate.wants_keyboard = file_dialog.is_open() || ctx.egui_wants_keyboard_input();

    Ok(())
}
