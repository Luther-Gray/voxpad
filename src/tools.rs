//! Tool input. Picking is DDA against the composite, with pre-stroke
//! visibility while a stroke is open. Every edit goes through the stroke
//! history; masks gate edits, never export.

use crate::camera::{camera_pose, FrameRequest};
use crate::gizmo::GizmoState;
use crate::ops;
use crate::render::RenderState;
use crate::state::{BisectPreview, Editor, MaskMode, MoveDrag, SelectDrag, Tool, UiGate};
use bevy::prelude::*;
use bevy::window::PrimaryWindow;
use bevy_panorbit_camera::PanOrbitCamera;
use glam::IVec3;
use std::f32::consts::FRAC_PI_2;
use voxpad_core::picking::{pick_with, Hit};
use voxpad_core::sculpt::{
    bisect_cap_cells, bisect_removals, brush_cells, clay_strips_changes, crease_changes,
    flatten_changes, grab_capture, grab_changes, smooth_changes, BisectPlane, SculptMode,
};
use voxpad_core::select::{
    connected_face_region, extrude_changes, move_changes, nudge_delta, AabbSel, SelectOp,
    Selection, SELECTION_CELL_LIMIT,
};
use voxpad_core::shapes::{flood_changes, flood_region, line, lock_aspect, shape_cells};

#[inline]
fn pressed(keys: &ButtonInput<KeyCode>, key: KeyCode) -> bool {
    keys.pressed(key)
}

fn do_pick(editor: &Editor, origin: Vec3, direction: Vec3) -> Option<Hit> {
    let dims = editor.layers.dims();
    let bounds = (
        IVec3::ZERO,
        IVec3::new(dims[0] as i32 - 1, dims[1] as i32 - 1, dims[2] as i32 - 1),
    );
    let active = editor.active_layer();
    let pre_stroke = editor.stroke_active;
    pick_with(
        |cell| {
            if pre_stroke {
                if let Some(before) = editor.history.pre_stroke_value(active, cell) {
                    if before != 0 {
                        return true;
                    }
                    // The active layer had air here before this stroke; other
                    // visible layers may still occlude the ray.
                    return editor
                        .layers
                        .layers
                        .iter()
                        .enumerate()
                        .rev()
                        .any(|(index, layer)| {
                            index != active && layer.visible && layer.grid.get(cell) != 0
                        });
                }
            }
            editor.layers.slot_at(cell) != 0
        },
        bounds,
        origin,
        direction,
    )
}

fn target_from_hit(hit: Hit) -> IVec3 {
    if hit.hit_voxel {
        if hit.normal == IVec3::ZERO {
            hit.cell
        } else {
            hit.cell + hit.normal
        }
    } else {
        hit.cell + hit.normal
    }
}

fn write_cell(editor: &mut Editor, cell: IVec3, slot: u8) {
    if !editor.mask.allows(cell) {
        return;
    }
    editor.history.record(&mut editor.layers, cell, slot);
}

fn write_cell_mirrored(editor: &mut Editor, cell: IVec3, slot: u8) {
    let dims = editor.layers.dims();
    for mirrored in editor.mirror.cells(cell, dims) {
        write_cell(editor, mirrored, slot);
    }
}

fn write_changes(editor: &mut Editor, changes: Vec<(IVec3, u8)>, mirrored: bool) {
    for (cell, slot) in changes {
        if mirrored {
            write_cell_mirrored(editor, cell, slot);
        } else {
            write_cell(editor, cell, slot);
        }
    }
}

/// Brush sizes are 1-based in the UI (1 = exactly one voxel).
fn brush_cells_for(size: u32, center: IVec3) -> Vec<IVec3> {
    if size <= 1 {
        vec![center]
    } else {
        brush_cells(center, size - 1)
    }
}

fn paint_mask(editor: &mut Editor, center: IVec3, erase: bool) {
    let radius = editor.mask_radius;
    let dims = editor.layers.dims();
    for cell in brush_cells_for(radius, center) {
        for mirrored in editor.mirror.cells(cell, dims) {
            if erase {
                editor.mask.remove(mirrored);
            } else {
                editor.mask.insert(mirrored);
            }
        }
    }
}

fn fuzzy_mask(editor: &mut Editor, seed: IVec3, erase: bool) {
    let composite = editor.layers.composite();
    let region = flood_region(&composite, seed);
    let dims = editor.layers.dims();
    for cell in region {
        for mirrored in editor.mirror.cells(cell, dims) {
            if erase {
                editor.mask.remove(mirrored);
            } else {
                editor.mask.insert(mirrored);
            }
        }
    }
}

fn apply_box_mask(editor: &mut Editor, preview: AabbSel, erase: bool) {
    let dims = editor.layers.dims();
    let max = IVec3::new(dims[0] as i32 - 1, dims[1] as i32 - 1, dims[2] as i32 - 1);
    let selection = AabbSel {
        min: (preview.min - IVec3::ONE).max(IVec3::ZERO),
        max: (preview.max + IVec3::ONE).min(max),
    };
    if selection.volume() > 500_000 {
        editor
            .status
            .error("Mask box: region is too large (500,000 cells max).");
        return;
    }
    for cell in selection.cells() {
        for mirrored in editor.mirror.cells(cell, dims) {
            if erase {
                editor.mask.remove(mirrored);
            } else {
                editor.mask.insert(mirrored);
            }
        }
    }
}

/// Where the placement/hover cursor should be drawn for the active tool.
pub fn cursor_cell(editor: &Editor, hit: Hit) -> IVec3 {
    match editor.tool {
        Tool::Brush | Tool::Line | Tool::Shape | Tool::Mask => target_from_hit(hit),
        _ => {
            if hit.hit_voxel {
                hit.cell
            } else {
                hit.cell + hit.normal
            }
        }
    }
}

fn begin_stroke(editor: &mut Editor) {
    let layer = editor.active_layer();
    editor.history.begin(layer);
    editor.stroke_active = true;
}

fn end_stroke(editor: &mut Editor) {
    editor.history.end();
    editor.stroke_active = false;
}

/// Undo with a loud status line when the stroke's layer was removed.
pub fn undo_once(editor: &mut Editor) {
    if editor.stroke_active {
        end_stroke(editor);
    }
    if editor
        .history
        .top_undo_has_missing_layer(editor.layers.layers.len())
    {
        editor
            .status
            .error("Undo rejected: the stroke belongs to a layer that no longer exists.");
        return;
    }
    if editor.history.undo(&mut editor.layers) {
        editor.status.info("Undo");
    } else {
        editor.status.info("Nothing to undo");
    }
}

pub fn redo_once(editor: &mut Editor) {
    if editor
        .history
        .top_redo_has_missing_layer(editor.layers.layers.len())
    {
        editor
            .status
            .error("Redo rejected: the stroke belongs to a layer that no longer exists.");
        return;
    }
    if editor.history.redo(&mut editor.layers) {
        editor.status.info("Redo");
    } else {
        editor.status.info("Nothing to redo");
    }
}

fn clamp_axis(value: i32, dim: u16) -> i32 {
    value.clamp(0, dim as i32 - 1)
}

/// Extrude drag distance. Prefer the screen-space projection of the face
/// normal (so dragging up on a top face keeps working even when the cursor
/// leaves the voxel), falling back to the cell delta when the normal points
/// almost straight at the camera.
fn extrude_drag_distance(
    editor: &Editor,
    cursor: Vec2,
    hit_cell: IVec3,
    start: IVec3,
    normal: IVec3,
) -> i32 {
    let step = editor.extrude_screen_step;
    let len2 = step.length_squared();
    if len2 > 4.0 {
        let delta = cursor - editor.extrude_start_cursor;
        (delta.dot(step) / len2).round() as i32
    } else {
        (hit_cell - start).dot(normal)
    }
}

fn clamp_selection(editor: &Editor, selection: AabbSel) -> AabbSel {
    let dims = editor.layers.dims();
    AabbSel {
        min: IVec3::new(
            clamp_axis(selection.min.x, dims[0]),
            clamp_axis(selection.min.y, dims[1]),
            clamp_axis(selection.min.z, dims[2]),
        ),
        max: IVec3::new(
            clamp_axis(selection.max.x, dims[0]),
            clamp_axis(selection.max.y, dims[1]),
            clamp_axis(selection.max.z, dims[2]),
        ),
    }
}

fn select_op(shift: bool, ctrl: bool) -> SelectOp {
    if shift {
        SelectOp::Add
    } else if ctrl {
        SelectOp::Subtract
    } else {
        SelectOp::Replace
    }
}

/// Recompute the box-select preview only when the box actually changed.
fn preview_box_selection(editor: &mut Editor, aabb: AabbSel) {
    let Some(drag) = editor.select_drag.as_ref() else {
        return;
    };
    let aabb = clamp_selection(editor, aabb);
    if drag.preview == Some(aabb) {
        return;
    }
    if aabb.volume() > SELECTION_CELL_LIMIT as u64 {
        if let Some(drag) = editor.select_drag.as_mut() {
            drag.preview = Some(aabb);
        }
        editor.status.error(format!(
            "Selection: box is too large ({SELECTION_CELL_LIMIT} cells max)."
        ));
        return;
    }
    let next = Selection::apply_aabb(&drag.base, aabb, drag.op);
    if next.len() > SELECTION_CELL_LIMIT {
        if let Some(drag) = editor.select_drag.as_mut() {
            drag.preview = Some(aabb);
        }
        editor.status.error(format!(
            "Selection: too large ({SELECTION_CELL_LIMIT} cells max)."
        ));
        return;
    }
    if let Some(drag) = editor.select_drag.as_mut() {
        drag.preview = Some(aabb);
    }
    editor.set_selection(Some(next));
}

fn selection_status(editor: &mut Editor) {
    let count = editor.selection.as_ref().map_or(0, Selection::len);
    editor.status.info(format!("Selection: {count} cells"));
}

fn sample_eyedropper(editor: &mut Editor, hit: Hit) {
    let slot = editor.layers.slot_at(hit.cell);
    if slot == 0 {
        return;
    }
    if editor.palette.is_air_slot(slot) {
        return;
    }
    editor.material_slot = slot;
    if let Some(material) = editor.palette.material(slot) {
        let id = material.id.clone();
        editor.status.info(format!("Picked material {id:?} (slot {slot})"));
    }
}

#[allow(clippy::too_many_arguments)]
fn apply_sculpt(
    editor: &mut Editor,
    hit: Option<Hit>,
    cursor: Vec2,
    camera: &Camera,
    camera_transform: &GlobalTransform,
    first: bool,
) {
    if editor.sculpt_mode == SculptMode::Bisect {
        return;
    }
    if editor.sculpt_mode == SculptMode::Grab {
        if first {
            let Some(hit) = hit else {
                return;
            };
            editor.sculpt_previous = None;
            let direction = camera
                .viewport_to_world(camera_transform, cursor)
                .map(|ray| *ray.direction)
                .unwrap_or(Vec3::NEG_Z);
            // The press ray passes through the surface point, so the initial
            // grab delta is exactly zero (no first-frame jump).
            editor.grab_anchor = surface_point(&hit);
            editor.grab_normal = direction;
            let params = editor.sculpt_params;
            let grab = {
                let grid = editor.layers.active_grid();
                grab_capture(grid, hit.cell, params, &editor.mask)
            };
            editor.sculpt_grab = Some(grab);
        } else if let Some(mut state) = editor.sculpt_grab.take() {
            if let Ok(ray) = camera.viewport_to_world(camera_transform, cursor) {
                let direction = *ray.direction;
                let denom = direction.dot(editor.grab_normal);
                if denom.abs() > 1e-5 {
                    let t = (editor.grab_anchor - ray.origin).dot(editor.grab_normal) / denom;
                    if t > 0.0 {
                        let world = ray.origin + direction * t;
                        let delta = world - editor.grab_anchor;
                        let changes = {
                            let grid = editor.layers.active_grid();
                            grab_changes(grid, &mut state, delta)
                        };
                        write_changes(editor, changes, false);
                    }
                }
            }
            editor.sculpt_grab = Some(state);
        }
        return;
    }

    let Some(hit) = hit else {
        return;
    };
    let normal = if hit.normal == IVec3::ZERO {
        IVec3::Y
    } else {
        hit.normal
    };
    let center = hit.cell;
    let material = editor.material_slot;
    let params = editor.sculpt_params;
    if first {
        editor.sculpt_previous = None;
    }
    let previous = editor.sculpt_previous;
    let changes = {
        let grid = editor.layers.active_grid();
        match editor.sculpt_mode {
            SculptMode::ClayStrips => {
                clay_strips_changes(grid, center, normal, previous, material, params)
            }
            SculptMode::Smooth => smooth_changes(grid, center, params),
            SculptMode::Crease => crease_changes(grid, center, normal, params),
            SculptMode::Flatten => flatten_changes(grid, center, normal, material, params),
            SculptMode::Bisect | SculptMode::Grab => Vec::new(),
        }
    };
    editor.sculpt_previous = Some(center);
    write_changes(editor, changes, true);
}

fn is_bisect(editor: &Editor) -> bool {
    editor.tool == Tool::Sculpt && editor.sculpt_mode == SculptMode::Bisect
}

fn unlock_bisect(editor: &mut Editor) {
    editor.cancel_bisect();
}

fn surface_point(hit: &Hit) -> Vec3 {
    let normal = if hit.normal == IVec3::ZERO {
        Vec3::ZERO
    } else {
        hit.normal.as_vec3() * 0.5
    };
    hit.cell.as_vec3() + Vec3::splat(0.5) + normal
}

fn ray_on_plane(
    camera: &Camera,
    camera_transform: &GlobalTransform,
    screen: Vec2,
    point: Vec3,
    normal: Vec3,
) -> Option<Vec3> {
    let ray = camera.viewport_to_world(camera_transform, screen).ok()?;
    let direction = *ray.direction;
    let denom = direction.dot(normal);
    if denom.abs() < 1e-5 {
        return None;
    }
    let t = (point - ray.origin).dot(normal) / denom;
    (t > 0.0).then(|| ray.origin + direction * t)
}

/// Recompute the cut line/plane from the locked pivot (or the hovered point).
fn update_bisect_preview(
    editor: &mut Editor,
    cursor: Vec2,
    hit: Option<Hit>,
    camera: &Camera,
    camera_transform: &GlobalTransform,
    window_size: Vec2,
) {
    let (pivot_screen, pivot_world) = if let Some(pivot) = editor.bisect.pivot {
        let screen = editor.bisect.pivot_screen;
        if (cursor - screen).length_squared() > 1.0 {
            editor.bisect.angle = (cursor.y - screen.y).atan2(cursor.x - screen.x);
        }
        (screen, pivot)
    } else {
        let Some(hit) = hit else {
            editor.bisect.preview = None;
            return;
        };
        editor.bisect.pivot_screen = cursor;
        (cursor, surface_point(&hit))
    };

    let step = window_size.min_element().max(64.0) * 0.25;
    let (sin, cos) = editor.bisect.angle.sin_cos();
    let p1_screen = pivot_screen + Vec2::new(cos, sin) * step;
    let side = if editor.bisect.discard_right { -1.0 } else { 1.0 };
    let discard_screen = pivot_screen + Vec2::new(-sin, cos) * step * side;

    let camera_pos = camera_transform.translation();
    let view_normal = (pivot_world - camera_pos)
        .try_normalize()
        .unwrap_or(Vec3::Z);
    let Some(p1) = ray_on_plane(camera, camera_transform, p1_screen, pivot_world, view_normal)
    else {
        editor.bisect.preview = None;
        return;
    };
    let Some(discard_point) = ray_on_plane(
        camera,
        camera_transform,
        discard_screen,
        pivot_world,
        view_normal,
    ) else {
        editor.bisect.preview = None;
        return;
    };

    let mut normal = (p1 - pivot_world).cross(camera_pos - pivot_world);
    if normal.length_squared() < 1e-8 {
        editor.bisect.preview = None;
        return;
    }
    normal = normal.normalize();
    // Positive distance is the keep side: flip so the discard preview is negative.
    if normal.dot(discard_point - pivot_world) > 0.0 {
        normal = -normal;
    }
    let u = (p1 - pivot_world).try_normalize().unwrap_or(Vec3::X);
    let mut v = normal.cross(u);
    if v.length_squared() < 1e-8 {
        editor.bisect.preview = None;
        return;
    }
    v = v.normalize();
    if v.dot(discard_point - pivot_world) < 0.0 {
        v = -v;
    }

    let dims = editor.layers.dims();
    let half_span = Vec3::new(dims[0] as f32, dims[1] as f32, dims[2] as f32)
        .length()
        .max(16.0);
    editor.bisect.preview = Some(BisectPreview {
        plane: BisectPlane {
            normal,
            point: pivot_world,
        },
        pivot: pivot_world,
        line: (pivot_world - u * half_span, pivot_world + u * half_span),
        u,
        v,
        half_span,
        extent: half_span,
    });
}

fn bisect_click(
    editor: &mut Editor,
    cursor: Vec2,
    hit: Option<Hit>,
    camera: &Camera,
    camera_transform: &GlobalTransform,
    window_size: Vec2,
) {
    if editor.bisect.pivot.is_none() {
        let Some(hit) = hit else {
            editor
                .status
                .info("Bisect: aim at a voxel to lock the pivot.");
            return;
        };
        update_bisect_preview(editor, cursor, Some(hit), camera, camera_transform, window_size);
        let Some(preview) = editor.bisect.preview.as_ref() else {
            return;
        };
        editor.bisect.pivot = Some(preview.pivot);
        editor.bisect.pivot_screen = cursor;
        editor
            .status
            .info("Bisect: pivot locked — aim the line, click again to cut (RMB/Esc cancels).");
    } else {
        update_bisect_preview(editor, cursor, hit, camera, camera_transform, window_size);
        let Some(preview) = editor.bisect.preview.clone() else {
            return;
        };
        execute_bisect(editor, preview.plane);
        unlock_bisect(editor);
    }
}

fn execute_bisect(editor: &mut Editor, plane: BisectPlane) {
    let active = editor.active_layer();
    let material = editor.material_slot;
    let mut per_layer: Vec<(usize, Vec<(IVec3, u8)>)> = Vec::new();
    let mut removed: Vec<IVec3> = Vec::new();
    for (index, layer) in editor.layers.layers.iter().enumerate() {
        if !layer.visible {
            continue;
        }
        let changes = bisect_removals(&layer.grid, &plane, &editor.mask);
        if changes.is_empty() {
            continue;
        }
        removed.extend(changes.iter().map(|(cell, _)| *cell));
        per_layer.push((index, changes));
    }
    if removed.is_empty() {
        editor
            .status
            .info("Bisect: cut missed — nothing on the discard side.");
        return;
    }
    let mut caps = if editor.bisect.cap && material != 0 {
        let composite = editor.layers.composite();
        bisect_cap_cells(&composite, &removed, &plane, &editor.mask)
    } else {
        Vec::new()
    };
    // Never overwrite a hidden active-layer voxel that the composite ignores.
    if !caps.is_empty() {
        let active_grid = &editor.layers.layers[active].grid;
        caps.retain(|&cell| active_grid.get(cell) == 0);
    }
    let cap_count = caps.len();
    let layer_count = per_layer.len();
    begin_stroke(editor);
    for (index, changes) in per_layer {
        for (cell, slot) in changes {
            editor.history.record_on(&mut editor.layers, index, cell, slot);
        }
    }
    for cell in caps {
        editor.history.record_on(&mut editor.layers, active, cell, material);
    }
    end_stroke(editor);
    editor.status.info(format!(
        "Bisected {} cells across {} layer(s), {cap_count} cap cell(s).",
        removed.len(),
        layer_count
    ));
}

fn brush_stroke_at(editor: &mut Editor, hit: Hit, tool: Tool, shift_line: bool) {
    let target = target_from_hit(hit);
    match tool {
        Tool::Brush => {
            if shift_line {
                if let Some(origin) = editor.last_place_cell {
                    if origin != target {
                        for point in line(origin, target) {
                            for cell in brush_cells_for(editor.brush_radius, point) {
                                write_cell_mirrored(editor, cell, editor.material_slot);
                            }
                        }
                    }
                }
            }
            for cell in brush_cells_for(editor.brush_radius, target) {
                write_cell_mirrored(editor, cell, editor.material_slot);
            }
            editor.last_place_cell = Some(target);
        }
        Tool::Eraser => {
            if hit.hit_voxel {
                for cell in brush_cells_for(editor.brush_radius, hit.cell) {
                    write_cell_mirrored(editor, cell, 0);
                }
            }
        }
        Tool::Paint if hit.hit_voxel => {
            let cells = {
                let grid = editor.layers.active_grid();
                brush_cells_for(editor.brush_radius, hit.cell)
                    .into_iter()
                    .filter(|&cell| grid.get(cell) != 0)
                    .collect::<Vec<_>>()
            };
            for cell in cells {
                write_cell_mirrored(editor, cell, editor.material_slot);
            }
        }
        _ => {}
    }
}

#[allow(clippy::too_many_arguments)]
pub fn tool_input_system(
    mut editor: ResMut<Editor>,
    gate: Res<UiGate>,
    gizmo: Res<GizmoState>,
    mouse: Res<ButtonInput<MouseButton>>,
    keys: Res<ButtonInput<KeyCode>>,
    time: Res<Time>,
    windows: Query<&Window, With<PrimaryWindow>>,
    cameras: Query<(&Camera, &GlobalTransform, &PanOrbitCamera)>,
    mut render: ResMut<RenderState>,
    mut frame: ResMut<FrameRequest>,
) {
    let editor = &mut *editor;

    // Alt-sticky eyedropper.
    let alt = pressed(&keys, KeyCode::AltLeft) || pressed(&keys, KeyCode::AltRight);
    if alt && !editor.alt_sticky && editor.tool != Tool::Eyedropper {
        editor.previous_tool = editor.tool;
        editor.set_tool(Tool::Eyedropper);
        editor.alt_sticky = true;
    } else if !alt && editor.alt_sticky {
        editor.set_tool(editor.previous_tool);
        editor.alt_sticky = false;
    }

    let ctrl = pressed(&keys, KeyCode::ControlLeft) || pressed(&keys, KeyCode::ControlRight);
    let shift = pressed(&keys, KeyCode::ShiftLeft) || pressed(&keys, KeyCode::ShiftRight);

    if !gate.wants_keyboard {
        if ctrl {
            if keys.just_pressed(KeyCode::KeyZ) {
                if shift {
                    redo_once(editor);
                } else {
                    undo_once(editor);
                }
            } else if keys.just_pressed(KeyCode::KeyY) {
                redo_once(editor);
            } else if keys.just_pressed(KeyCode::KeyS) {
                let pose = cameras
                    .single()
                    .ok()
                    .map(|(_, transform, camera)| camera_pose(camera, transform));
                ops::save_project(editor, pose);
            } else if keys.just_pressed(KeyCode::KeyO) {
                ops::load_project(editor, &mut render, &mut frame);
            } else if keys.just_pressed(KeyCode::KeyE) {
                ops::export_pack(editor);
            } else if keys.just_pressed(KeyCode::KeyN) {
                ops::new_project(editor, &mut render, &mut frame);
            } else if keys.just_pressed(KeyCode::KeyD) {
                editor.clear_selection();
                editor.status.info("Deselected");
            }
        } else {
            for tool in Tool::ALL {
                let key = match tool {
                    Tool::Brush => KeyCode::KeyB,
                    Tool::Eraser => KeyCode::KeyE,
                    Tool::Paint => KeyCode::KeyP,
                    Tool::Eyedropper => KeyCode::KeyI,
                    Tool::Line => KeyCode::KeyL,
                    Tool::Shape => KeyCode::KeyS,
                    Tool::Sculpt => KeyCode::KeyC,
                    Tool::Select => KeyCode::KeyV,
                    Tool::Mask => KeyCode::KeyK,
                    Tool::Move => KeyCode::KeyG,
                    Tool::Extrude => KeyCode::KeyX,
                };
                if keys.just_pressed(key) {
                    editor.set_tool(tool);
                    editor.expanded_tool = Some(tool);
                }
            }
            if keys.just_pressed(KeyCode::KeyM) {
                editor.mirror = if editor.mirror.enabled() {
                    voxpad_core::mirror::Mirror::default()
                } else {
                    voxpad_core::mirror::Mirror::ALL
                };
            }
            if keys.just_pressed(KeyCode::KeyT) {
                editor.lighting = !editor.lighting;
                render.rebuild_all = true;
            }
            if keys.just_pressed(KeyCode::KeyF) {
                frame.pending = true;
            }
            let sculpt_modes = [
                (KeyCode::Digit1, SculptMode::ClayStrips),
                (KeyCode::Digit2, SculptMode::Bisect),
                (KeyCode::Digit3, SculptMode::Smooth),
                (KeyCode::Digit4, SculptMode::Crease),
                (KeyCode::Digit5, SculptMode::Grab),
                (KeyCode::Digit6, SculptMode::Flatten),
            ];
            for (key, mode) in sculpt_modes {
                if keys.just_pressed(key) {
                    editor.sculpt_mode = mode;
                    if mode != SculptMode::Bisect {
                        unlock_bisect(editor);
                    }
                }
            }
            if keys.just_pressed(KeyCode::Escape) && is_bisect(editor) {
                unlock_bisect(editor);
                editor.status.info("Bisect cancelled");
            }
        }
    }

    // Arrow-key nudge for the Move tool (←/→ X, ↑/↓ Z, Shift+↑/↓ Y).
    if !gate.wants_keyboard && editor.tool == Tool::Move && !editor.suppress_press {
        let nudge = editor.selection.as_ref().map(|selection| {
            let delta = nudge_delta(
                keys.just_pressed(KeyCode::ArrowLeft),
                keys.just_pressed(KeyCode::ArrowRight),
                keys.just_pressed(KeyCode::ArrowUp),
                keys.just_pressed(KeyCode::ArrowDown),
                shift,
            );
            (selection.clone(), delta)
        });
        if let Some((original, delta)) = nudge {
            if delta != IVec3::ZERO {
                let cells: Vec<IVec3> = original.cells().copied().collect();
                let changes = {
                    let grid = editor.layers.active_grid();
                    move_changes(grid, &cells, delta)
                };
                if !changes.is_empty() {
                    begin_stroke(editor);
                    write_changes(editor, changes, false);
                    end_stroke(editor);
                    let mut moved = original;
                    moved.translate(delta);
                    moved.retain_in_bounds(editor.layers.dims());
                    editor.set_selection(Some(moved));
                    editor.status.info(format!("Nudged selection by {}", fmt(delta)));
                }
            }
        }
    }

    let Some(window) = windows.single().ok() else {
        return;
    };    let Some(cursor) = window.cursor_position() else {
        return;
    };
    let Ok((camera, camera_transform, _)) = cameras.single() else {
        return;
    };
    let Ok(ray) = camera.viewport_to_world(camera_transform, cursor) else {
        return;
    };

    let blocked = gate.pointer_over_ui
        || gizmo.over_gizmo
        || gizmo.dragging
        || editor.dragging_any_light();
    let hit = do_pick(editor, ray.origin, *ray.direction);
    if !blocked {
        editor.last_hit = hit;
    }

    let just_pressed = mouse.just_pressed(MouseButton::Left);
    let held = mouse.pressed(MouseButton::Left);
    let released = mouse.just_released(MouseButton::Left);

    if blocked {
        if released {
            if editor.stroke_active {
                end_stroke(editor);
            }
            editor.shape_anchor = None;
            editor.select_drag = None;
            if let Some(drag) = editor.move_anchor.take() {
                // The move was aborted before release; drop the phantom preview.
                editor.set_selection(Some(drag.original));
            }
            editor.extrude_anchor = None;
            editor.extrude_region.clear();
            editor.extrude_distance = 0;
            editor.extrude_screen_step = Vec2::ZERO;
            editor.extrude_start_cursor = Vec2::ZERO;
            editor.mask_anchor = None;
            editor.mask_preview = None;
            editor.sculpt_previous = None;
            editor.sculpt_grab = None;
            editor.suppress_press = false;
        }
        return;
    }

    let window_size = Vec2::new(window.width(), window.height());
    let right_pressed = mouse.just_pressed(MouseButton::Right);
    let right_released = mouse.just_released(MouseButton::Right);
    if is_bisect(editor) {
        if editor.bisect.pivot.is_some() {
            update_bisect_preview(editor, cursor, hit, camera, camera_transform, window_size);
        } else if let Some(hit) = hit {
            update_bisect_preview(editor, cursor, Some(hit), camera, camera_transform, window_size);
        } else {
            editor.bisect.preview = None;
        }
        if right_pressed {
            editor.bisect.rmb_press = Some((cursor, false));
        }
        if let Some((press, moved)) = editor.bisect.rmb_press.as_mut() {
            if (cursor - *press).length() > 3.0 {
                *moved = true;
            }
        }
        if right_released {
            let was_click = editor
                .bisect
                .rmb_press
                .take()
                .is_some_and(|(_, moved)| !moved);
            if was_click && editor.bisect.pivot.is_some() {
                unlock_bisect(editor);
                editor.status.info("Bisect pivot unlocked");
            }
        }
    } else if editor.bisect.preview.is_some() {
        editor.bisect.preview = None;
    }

    if just_pressed && !editor.suppress_press && is_bisect(editor) {
        bisect_click(editor, cursor, hit, camera, camera_transform, window_size);
        return;
    }

    let now = time.elapsed_secs_f64();
    let cell_key = hit.map(|hit| hit.cell);
    let double_click = just_pressed
        && cell_key.is_some()
        && cell_key == editor.last_click_cell
        && now - editor.last_click_time < 0.35;
    if just_pressed {
        editor.last_click_time = now;
        editor.last_click_cell = cell_key;
    }

    if just_pressed && !editor.suppress_press {
        let Some(hit) = hit else {
            return;
        };
        match editor.tool {
            Tool::Paint if double_click && hit.hit_voxel => {
                let changes = {
                    let grid = editor.layers.active_grid();
                    flood_changes(grid, hit.cell, editor.material_slot)
                };
                begin_stroke(editor);
                write_changes(editor, changes, true);
                end_stroke(editor);
                editor.status.info("Flood paint");
                editor.suppress_press = true;
            }
            Tool::Select if double_click && hit.hit_voxel => {
                let composite = editor.layers.composite();
                let region = flood_region(&composite, hit.cell);
                if region.len() > SELECTION_CELL_LIMIT {
                    editor.status.error(format!(
                        "Selection: region is too large ({SELECTION_CELL_LIMIT} cells max)."
                    ));
                } else {
                    let op = select_op(shift, ctrl);
                    let base = editor.selection.clone().unwrap_or_default();
                    let next = Selection::apply_cells(&base, &region, op);
                    if next.len() > SELECTION_CELL_LIMIT {
                        editor.status.error(format!(
                            "Selection: too large ({SELECTION_CELL_LIMIT} cells max)."
                        ));
                    } else {
                        let count = next.len();
                        editor.set_selection(Some(next));
                        editor.status.info(format!("Selection: {count} cells"));
                    }
                }
                editor.suppress_press = true;
            }
            Tool::Mask if double_click && hit.hit_voxel => {
                fuzzy_mask(editor, hit.cell, shift);
                editor.status.info(format!("Mask: {} cells", editor.mask.len()));
                editor.suppress_press = true;
            }
            Tool::Eyedropper => sample_eyedropper(editor, hit),
            Tool::Brush | Tool::Eraser | Tool::Paint => {
                begin_stroke(editor);
                brush_stroke_at(editor, hit, editor.tool, shift);
            }
            Tool::Sculpt => {
                begin_stroke(editor);
                apply_sculpt(editor, Some(hit), cursor, camera, camera_transform, true);
            }
            Tool::Line => {
                let target = target_from_hit(hit);
                if let Some(anchor) = editor.line_anchor.take() {
                    begin_stroke(editor);
                    for cell in line(anchor, target) {
                        write_cell_mirrored(editor, cell, editor.material_slot);
                    }
                    end_stroke(editor);
                    editor.status.info(format!("Line: {} → {}", fmt(anchor), fmt(target)));
                } else {
                    editor.line_anchor = Some(target);
                    editor.status.info(format!("Line start {}", fmt(target)));
                }
            }
            Tool::Shape => {
                let axis = if hit.normal.x != 0 {
                    0
                } else if hit.normal.z != 0 {
                    2
                } else {
                    1
                };
                let anchor = target_from_hit(hit);
                editor.shape_anchor = Some((anchor, axis));
                editor.status.info("Shape: drag out, release to apply");
            }
            Tool::Select => {
                let axis = if hit.normal.y != 0 {
                    1
                } else if hit.normal.z != 0 {
                    2
                } else {
                    0
                };
                let op = select_op(shift, ctrl);
                let base = if op == SelectOp::Replace {
                    Selection::default()
                } else {
                    editor.selection.clone().unwrap_or_default()
                };
                editor.select_drag = Some(SelectDrag {
                    anchor: hit.cell,
                    axis,
                    base,
                    op,
                    preview: None,
                });
                preview_box_selection(
                    editor,
                    AabbSel::on_plane(axis, hit.cell[axis], hit.cell, hit.cell),
                );
            }
            Tool::Mask => match editor.mask_mode {
                MaskMode::Brush => {
                    let target = target_from_hit(hit);
                    paint_mask(editor, target, shift);
                    editor.status.info(format!("Mask: {} cells", editor.mask.len()));
                }
                MaskMode::Box => {
                    let axis = if hit.normal.x != 0 {
                        0
                    } else if hit.normal.z != 0 {
                        2
                    } else {
                        1
                    };
                    editor.mask_anchor = Some((hit.cell, axis));
                    editor.mask_preview = Some(clamp_selection(
                        editor,
                        AabbSel::on_plane(axis, hit.cell[axis], hit.cell, hit.cell),
                    ));
                    editor.status.info("Mask box: drag out, release to apply");
                }
            },
            Tool::Move => {
                if let Some(selection) = &editor.selection {
                    if selection.contains(hit.cell) {
                        editor.move_anchor = Some(MoveDrag {
                            start: hit.cell,
                            original: selection.clone(),
                            preview_delta: IVec3::ZERO,
                        });
                    } else {
                        editor.status.error("Move: click inside the selection.");
                    }
                } else {
                    editor.status.error("Move: make a selection first.");
                }
            }
            Tool::Extrude => {
                if !hit.hit_voxel {
                    editor.status.error("Extrude: aim at a voxel face.");
                } else if hit.normal == IVec3::ZERO {
                    editor.status.error("Extrude: no exposed face under the cursor.");
                } else {
                    let normal = hit.normal;
                    let region = {
                        let grid = editor.layers.active_grid();
                        connected_face_region(grid, hit.cell, normal, 200_000)
                    };
                    if region.is_empty() {
                        editor.status.error(
                            "Extrude: that face is not on the active layer (or its material is disconnected).",
                        );
                    } else {
                        let face_center =
                            hit.cell.as_vec3() + Vec3::splat(0.5) + hit.normal.as_vec3() * 0.5;
                        let step = camera
                            .world_to_viewport(
                                camera_transform,
                                face_center + hit.normal.as_vec3(),
                            )
                            .ok()
                            .zip(
                                camera
                                    .world_to_viewport(camera_transform, face_center)
                                    .ok(),
                            )
                            .map(|(next, base)| next - base)
                            .unwrap_or(Vec2::ZERO);
                        editor.extrude_anchor = Some((hit.cell, normal));
                        editor.extrude_region = region;
                        editor.extrude_distance = 0;
                        editor.extrude_screen_step = step;
                        editor.extrude_start_cursor = cursor;
                        editor.status.info(format!(
                            "Extrude: {} connected face cells — drag along the face normal",
                            editor.extrude_region.len()
                        ));
                    }
                }
            }
        }
    }

    if held && !just_pressed && !editor.suppress_press {
        // Extrude follows the screen projection of the face normal, so the
        // preview keeps working even when the cursor ray leaves the voxel.
        if editor.tool == Tool::Extrude {
            if let Some((start, normal)) = editor.extrude_anchor {
                let hit_cell = hit.map_or(start, |hit| hit.cell);
                editor.extrude_distance =
                    extrude_drag_distance(editor, cursor, hit_cell, start, normal);
            }
        }
        if editor.tool == Tool::Sculpt && editor.sculpt_mode == SculptMode::Grab {
            apply_sculpt(editor, hit, cursor, camera, camera_transform, false);
        } else if let Some(hit) = hit {
            match editor.tool {
                Tool::Brush | Tool::Eraser | Tool::Paint => {
                    brush_stroke_at(editor, hit, editor.tool, false);
                }
                Tool::Sculpt => {
                    apply_sculpt(editor, Some(hit), cursor, camera, camera_transform, false);
                }
                Tool::Select => {
                    let anchor = editor
                        .select_drag
                        .as_ref()
                        .map(|drag| (drag.anchor, drag.axis));
                    if let Some((anchor, axis)) = anchor {
                        preview_box_selection(
                            editor,
                            AabbSel::on_plane(axis, anchor[axis], anchor, hit.cell),
                        );
                    }
                }
                Tool::Mask => match editor.mask_mode {
                    MaskMode::Brush => {
                        let target = target_from_hit(hit);
                        paint_mask(editor, target, shift);
                    }
                    MaskMode::Box => {
                        if let Some((anchor, axis)) = editor.mask_anchor {
                            editor.mask_preview = Some(clamp_selection(
                                editor,
                                AabbSel::on_plane(axis, anchor[axis], anchor, hit.cell),
                            ));
                        }
                    }
                },
                Tool::Move => {
                    let next = editor.move_anchor.as_ref().and_then(|drag| {
                        let delta = hit.cell - drag.start;
                        (delta != drag.preview_delta).then(|| (drag.original.clone(), delta))
                    });
                    if let Some((original, delta)) = next {
                        let mut moved = original;
                        moved.translate(delta);
                        moved.retain_in_bounds(editor.layers.dims());
                        if let Some(drag) = editor.move_anchor.as_mut() {
                            drag.preview_delta = delta;
                        }
                        editor.set_selection(Some(moved));
                    }
                }
                Tool::Eyedropper => sample_eyedropper(editor, hit),
                _ => {}
            }
        }
    }

    if released {
        match editor.tool {
            Tool::Brush | Tool::Eraser | Tool::Paint => {
                end_stroke(editor);
            }
            Tool::Sculpt => {
                end_stroke(editor);
                editor.sculpt_previous = None;
                editor.sculpt_grab = None;
                editor.bisect.rmb_press = None;
            }
            Tool::Shape => {
                if let (Some((anchor, axis)), Some(hit)) = (editor.shape_anchor.take(), hit) {
                    let mut corner = target_from_hit(hit);
                    if shift {
                        corner = lock_aspect(anchor, corner);
                    }
                    let cells = shape_cells(editor.shape_kind, anchor, corner, axis);
                    begin_stroke(editor);
                    for cell in cells {
                        write_cell_mirrored(editor, cell, editor.material_slot);
                    }
                    end_stroke(editor);
                    editor.status.info(format!("{} applied", editor.shape_kind.label()));
                }
            }
            Tool::Select => {
                editor.select_drag = None;
                selection_status(editor);
            }
            Tool::Move => {
                if let Some(drag) = editor.move_anchor.take() {
                    let delta = hit.map_or(IVec3::ZERO, |hit| hit.cell - drag.start);
                    if delta == IVec3::ZERO {
                        // No net move (or the cursor left the model): keep the
                        // original set instead of leaving a phantom preview.
                        editor.set_selection(Some(drag.original));
                    } else if drag.original.len() > SELECTION_CELL_LIMIT {
                        editor.set_selection(Some(drag.original));
                        editor.status.error(format!(
                            "Move: selection is too large ({SELECTION_CELL_LIMIT} cells max)."
                        ));
                    } else {
                        let cells: Vec<IVec3> = drag.original.cells().copied().collect();
                        let changes = {
                            let grid = editor.layers.active_grid();
                            move_changes(grid, &cells, delta)
                        };
                        begin_stroke(editor);
                        write_changes(editor, changes, false);
                        end_stroke(editor);
                        let mut moved = drag.original;
                        moved.translate(delta);
                        moved.retain_in_bounds(editor.layers.dims());
                        let count = moved.len();
                        editor.set_selection(Some(moved));
                        editor.status.info(format!("Moved {count} cells by {}", fmt(delta)));
                    }
                }
            }
            Tool::Extrude => {
                if let Some((start, normal)) = editor.extrude_anchor.take() {
                    let distance = extrude_drag_distance(editor, cursor, hit.map_or(start, |h| h.cell), start, normal);
                    let region = std::mem::take(&mut editor.extrude_region);
                    editor.extrude_distance = 0;
                    editor.extrude_screen_step = Vec2::ZERO;
                    editor.extrude_start_cursor = Vec2::ZERO;
                    if distance != 0 && !region.is_empty() {
                        if region.len() > 200_000 {
                            editor
                                .status
                                .error("Extrude: face region is too large (200,000 cells max).");
                        } else {
                            let changes = {
                                let grid = editor.layers.active_grid();
                                extrude_changes(
                                    grid,
                                    &region,
                                    normal,
                                    distance,
                                    editor.material_slot,
                                )
                            };
                            begin_stroke(editor);
                            write_changes(editor, changes, false);
                            end_stroke(editor);
                            editor.status.info(format!(
                                "Extruded {} face cells by {}",
                                region.len(),
                                distance
                            ));
                        }
                    }
                }
                editor.extrude_region.clear();
                editor.extrude_distance = 0;
            }
            Tool::Mask => {
                if editor.mask_mode == MaskMode::Box {
                    if let Some(preview) = editor.mask_preview.take() {
                        apply_box_mask(editor, preview, shift);
                        editor.status.info(format!("Mask: {} cells", editor.mask.len()));
                    }
                }
                editor.mask_anchor = None;
            }
            _ => {}
        }
        editor.suppress_press = false;
    }
}

fn fmt(cell: IVec3) -> String {
    format!("({}, {}, {})", cell.x, cell.y, cell.z)
}

/// Camera-gizmo drag also uses LMB; keep the main camera's pitch sane if a
/// save/load restores a wild pose.
pub fn clamp_camera_pitch(mut cameras: Query<&mut PanOrbitCamera>) {
    for mut camera in &mut cameras {
        camera.target_pitch = camera
            .target_pitch
            .clamp(-FRAC_PI_2 + 0.05, FRAC_PI_2 - 0.05);
    }
}
