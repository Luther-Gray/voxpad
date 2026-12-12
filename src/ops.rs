//! File operations and stamp export. All format work delegates to
//! `voxpad-core`; this module only translates editor state.

use crate::camera::FrameRequest;
use crate::render::RenderState;
use crate::state::Editor;
use glam::{IVec3, Vec2};
use voxpad_core::io_util::atomic_write;
use voxpad_core::pack::{self, ExportRecord, ExportStamp, FLAG_RESERVED_MASK};
use voxpad_core::palette::load_palette;
use voxpad_core::project::{load_project as core_load, save_project as core_save, CameraPose, Project, ProjectMeta};
use voxpad_core::grid::LayerStack;

pub fn new_project(editor: &mut Editor, render: &mut RenderState, frame: &mut FrameRequest) {
    let dims = [editor.new_dims; 3];
    editor.layers = LayerStack::new(dims);
    editor.history.clear();
    editor.lights.clear();
    editor.dragging_light = None;
    editor.light_axis_drag = None;
    editor.clear_selection();
    editor.mask.clear();
    editor.mask_anchor = None;
    editor.mask_preview = None;
    editor.anchor = [0, 0, 0];
    editor.placement_flags = 0;
    editor.project_name = "Untitled".to_owned();
    editor.last_place_cell = None;
    editor.line_anchor = None;
    editor.shape_anchor = None;
    editor.move_anchor = None;
    editor.extrude_anchor = None;
    editor.extrude_region.clear();
    editor.extrude_distance = 0;
    editor.extrude_screen_step = Vec2::ZERO;
    editor.extrude_start_cursor = Vec2::ZERO;
    editor.sculpt_previous = None;
    editor.sculpt_grab = None;
    editor.bisect = crate::state::BisectState::default();
    editor.status.info(format!("New {}³ project", editor.new_dims));
    render.rebuild_all = true;
    frame.pending = true;
    frame.pose = None;
}

pub fn save_project(editor: &mut Editor, camera: Option<CameraPose>) -> bool {
    let project = Project {
        meta: ProjectMeta {
            name: editor.project_name.clone(),
            dims: editor.layers.dims(),
            anchor: editor.anchor,
            placement_flags: editor.placement_flags,
            palette_signature: editor.palette.identifier_signature().to_owned(),
        },
        layers: editor.layers.clone(),
        lights: editor.lights.clone(),
        camera,
    };
    match core_save(std::path::Path::new(&editor.project_path), &project, &editor.palette) {
        Ok(()) => {
            let path = editor.project_path.clone();
            editor.note_recent_project(&path);
            editor.status.info(format!("Saved {path}"));
            true
        }
        Err(error) => {
            editor.set_error(error);
            false
        }
    }
}

pub fn load_project(editor: &mut Editor, render: &mut RenderState, frame: &mut FrameRequest) -> bool {
    match core_load(
        std::path::Path::new(&editor.project_path),
        &editor.palette,
    ) {
        Ok(project) => {
            editor.layers = project.layers;
            editor.lights = project.lights;
            editor.dragging_light = None;
            editor.light_axis_drag = None;
            editor.project_name = project.meta.name;
            editor.anchor = project.meta.anchor;
            editor.placement_flags = project.meta.placement_flags;
            editor.history.clear();
            editor.clear_selection();
            editor.mask.clear();
            editor.mask_anchor = None;
            editor.mask_preview = None;
            editor.last_place_cell = None;
            editor.line_anchor = None;
            editor.shape_anchor = None;
                    editor.move_anchor = None;
            editor.extrude_anchor = None;
            editor.extrude_region.clear();
            editor.extrude_distance = 0;
            editor.extrude_screen_step = Vec2::ZERO;
            editor.extrude_start_cursor = Vec2::ZERO;
            editor.ensure_valid_material();
            let path = editor.project_path.clone();
            editor.note_recent_project(&path);
            editor.status.info(format!(
                "Loaded {path} — {} layer(s), volume {:?}",
                editor.layers.layers.len(),
                editor.layers.dims()
            ));
            render.rebuild_all = true;
            render.mini_dirty = 4;
            frame.pending = true;
            frame.pose = project.camera;
            true
        }
        Err(error) => {
            editor.set_error(error);
            false
        }
    }
}

pub fn load_palette_file(editor: &mut Editor, render: &mut RenderState) -> bool {
    let mut loaded_path = editor.palette_path.clone();
    match load_palette(std::path::Path::new(&loaded_path)) {
        Ok(palette) => {
            let count = palette.paintable_count();
            // Keep a copy in the config palette library so the dock becomes a
            // dynamic chooser; if copying fails, the original path still works.
            if let Some(copy) = voxpad_core::config::ensure_library_copy(std::path::Path::new(&loaded_path)) {
                loaded_path = copy.display().to_string();
                editor.palette_path = loaded_path.clone();
            }
            editor.palette = palette;
            editor.palette_source = format!("Loaded {loaded_path}");
            editor.ensure_valid_material();
            editor.error_detail = None;
            editor.note_recent_palette(&loaded_path);
            editor.status.info(format!(
                "Palette loaded: {count} paintable materials (of 255). Existing voxels keep their slots; reload the project to re-resolve material ids."
            ));
            render.rebuild_all = true;
            render.mini_dirty = 2;
            true
        }
        Err(error) => {
            editor.set_error(error);
            false
        }
    }
}

pub fn sanitize_stamp_name(name: &str) -> String {
    let mut out = String::with_capacity(name.len());
    for ch in name.chars() {
        if ch.is_ascii_alphanumeric() || matches!(ch, '_' | '-' | ' ') {
            out.push(ch);
        } else {
            out.push('_');
        }
    }
    let out = out.trim().to_owned();
    let out = if out.is_empty() { "Stamp".to_owned() } else { out };
    out.chars().take(64).collect()
}

pub fn set_anchor_from_hit(editor: &mut Editor) {
    let Some(hit) = editor.last_hit else {
        editor.status.error("Anchor: no cursor hit yet — hover the canvas first.");
        return;
    };
    let composite = editor.layers.composite();
    let Some((min, max)) = composite.tight_bounds() else {
        editor.status.error("Anchor: the visible model is empty.");
        return;
    };
    let target = if hit.hit_voxel {
        hit.cell
    } else {
        hit.cell + hit.normal
    };
    let bounds = (max - min + IVec3::ONE).max(IVec3::ONE);
    let local = (target - min).clamp(IVec3::ZERO, bounds - IVec3::ONE);
    editor.anchor = [local.x as u16, local.y as u16, local.z as u16];
    editor.status.info(format!(
        "Anchor set to local ({}, {}, {})",
        editor.anchor[0], editor.anchor[1], editor.anchor[2]
    ));
}

/// Build and write a single-stamp pack from the visible composite.
pub fn export_pack(editor: &mut Editor) -> bool {
    if editor.placement_flags & FLAG_RESERVED_MASK != 0 {
        editor
            .status
            .error("Placement flags contain reserved bits; clear them before exporting.");
        return false;
    }
    let composite = editor.layers.composite();
    let Some((min, max)) = composite.tight_bounds() else {
        editor
            .status
            .error("Export: the visible composite is empty; nothing to export.");
        return false;
    };
    let extent = max - min + IVec3::ONE;
    let bounds = [
        extent.x as u16,
        extent.y as u16,
        extent.z as u16,
    ];
    for (axis, axis_name) in ["x", "y", "z"].iter().enumerate() {
        if editor.anchor[axis] >= bounds[axis] {
            editor.status.error(format!(
                "Export: anchor_{axis_name} {} is outside tight bounds {}",
                editor.anchor[axis], bounds[axis]
            ));
            return false;
        }
    }

    let records: Vec<ExportRecord> = composite
        .occupied_sorted()
        .into_iter()
        .map(|(cell, slot)| {
            let local = cell - min;
            ExportRecord {
                cell: [local.x as u16, local.y as u16, local.z as u16],
                material_slot: slot,
                normal: 0,
            }
        })
        .collect();
    let stamp = ExportStamp {
        name: sanitize_stamp_name(&editor.project_name),
        bounds,
        anchor: editor.anchor,
        flags: editor.placement_flags,
        records,
    };

    match pack::encode_stamp(&stamp, &editor.palette) {
        Ok(bytes) => {
            let path = std::path::Path::new(&editor.pack_path);
            if let Err(err) = atomic_write(path, &bytes) {
                editor
                    .status
                    .error(format!("Cannot write {}: {err}", path.display()));
                return false;
            }
            let hash = u64::from_le_bytes(bytes[pack::HASH_RANGE].try_into().unwrap());
            let records = stamp.records.len();
            editor.status.info(format!(
                "Exported {} — 1 stamp, {} records, {} bytes, FNV-1a 0x{hash:016x}",
                editor.pack_path,
                records,
                bytes.len()
            ));
            editor.clear_error();
            true
        }
        Err(error) => {
            editor.set_error(error);
            false
        }
    }
}

pub fn validate_pack(editor: &mut Editor) {
    let path = std::path::Path::new(&editor.pack_path);
    let bytes = match std::fs::read(path) {
        Ok(bytes) => bytes,
        Err(err) => {
            editor
                .status
                .error(format!("Cannot read {}: {err}", path.display()));
            return;
        }
    };
    match pack::decode(&bytes, &editor.palette) {
        Ok(pack) => {
            let hash = u64::from_le_bytes(bytes[pack::HASH_RANGE].try_into().unwrap());
            editor.status.info(format!(
                "Pack OK — {} stamp(s), {} names, {} records, {} bytes, FNV 0x{hash:016x}",
                pack.stamps.len(),
                pack.names.len(),
                pack.record_count(),
                bytes.len()
            ));
            editor.clear_error();
        }
        Err(error) => editor.set_error(error),
    }
}
