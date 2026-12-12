//! Viewport overlays drawn with Bevy gizmos: floor grid, volume box, mirror
//! planes, selection/mask bounds and the hover cell. These are chrome only —
//! never part of the document, never exported.

use crate::gizmo::GizmoState;
use crate::state::{Editor, UiGate};
use bevy::camera::visibility::RenderLayers;
use bevy::prelude::*;
use glam::IVec3;
use voxpad_core::picking::Hit;

#[derive(Default, Reflect, GizmoConfigGroup)]
pub struct OverlayGizmos;

pub fn configure_overlay_gizmos(mut store: ResMut<GizmoConfigStore>) {
    let (config, _) = store.config_mut::<OverlayGizmos>();
    config.render_layers = RenderLayers::layer(3);
    config.line.width = 1.5;
}

fn draw_box(gizmos: &mut Gizmos<OverlayGizmos>, min: Vec3, max: Vec3, color: Color) {
    let corners = [
        Vec3::new(min.x, min.y, min.z),
        Vec3::new(max.x, min.y, min.z),
        Vec3::new(max.x, max.y, min.z),
        Vec3::new(min.x, max.y, min.z),
        Vec3::new(min.x, min.y, max.z),
        Vec3::new(max.x, min.y, max.z),
        Vec3::new(max.x, max.y, max.z),
        Vec3::new(min.x, max.y, max.z),
    ];
    let edges = [
        (0, 1),
        (1, 2),
        (2, 3),
        (3, 0),
        (4, 5),
        (5, 6),
        (6, 7),
        (7, 4),
        (0, 4),
        (1, 5),
        (2, 6),
        (3, 7),
    ];
    for (a, b) in edges {
        gizmos.line(corners[a], corners[b], color);
    }
}

fn target_cell(hit: Hit) -> IVec3 {
    if hit.hit_voxel && hit.normal != IVec3::ZERO {
        hit.cell + hit.normal
    } else if hit.hit_voxel {
        hit.cell
    } else {
        hit.cell + hit.normal
    }
}

pub fn draw_editor_overlays(
    mut gizmos: Gizmos<OverlayGizmos>,
    editor: Res<Editor>,
    gate: Res<UiGate>,
    gizmo: Res<GizmoState>,
) {
    let dims = editor.layers.dims();
    let size = Vec3::new(dims[0] as f32, dims[1] as f32, dims[2] as f32);
    let grid_color = Color::srgba(0.36, 0.39, 0.44, 0.55);
    let volume_color = Color::srgba(0.55, 0.6, 0.68, 0.5);

    let max_dim = dims.iter().copied().max().unwrap_or(64);
    let step = match max_dim {
        0..=32 => 4,
        33..=64 => 8,
        65..=128 => 16,
        129..=256 => 32,
        _ => 64,
    };

    // Floor grid.
    let mut i = 0;
    while i <= dims[0] {
        gizmos.line(
            Vec3::new(i as f32, 0.0, 0.0),
            Vec3::new(i as f32, 0.0, dims[2] as f32),
            grid_color,
        );
        i += step;
    }
    let mut i = 0;
    while i <= dims[2] {
        gizmos.line(
            Vec3::new(0.0, 0.0, i as f32),
            Vec3::new(dims[0] as f32, 0.0, i as f32),
            grid_color,
        );
        i += step;
    }

    // Axis lines at the origin corner.
    gizmos.line(Vec3::ZERO, Vec3::X * 8.0, Color::srgb(0.9, 0.3, 0.3));
    gizmos.line(Vec3::ZERO, Vec3::Y * 8.0, Color::srgb(0.35, 0.9, 0.45));
    gizmos.line(Vec3::ZERO, Vec3::Z * 8.0, Color::srgb(0.4, 0.6, 1.0));

    draw_box(&mut gizmos, Vec3::ZERO, size, volume_color);

    // Mirror planes.
    if editor.mirror.x {
        let x = dims[0] as f32 * 0.5;
        draw_box(
            &mut gizmos,
            Vec3::new(x, 0.0, 0.0),
            Vec3::new(x, dims[1] as f32, dims[2] as f32),
            Color::srgba(0.95, 0.3, 0.3, 0.4),
        );
    }
    if editor.mirror.y {
        let y = dims[1] as f32 * 0.5;
        draw_box(
            &mut gizmos,
            Vec3::new(0.0, y, 0.0),
            Vec3::new(dims[0] as f32, y, dims[2] as f32),
            Color::srgba(0.35, 0.95, 0.45, 0.4),
        );
    }
    if editor.mirror.z {
        let z = dims[2] as f32 * 0.5;
        draw_box(
            &mut gizmos,
            Vec3::new(0.0, 0.0, z),
            Vec3::new(dims[0] as f32, dims[1] as f32, z),
            Color::srgba(0.4, 0.6, 1.0, 0.4),
        );
    }

    if let Some(selection) = editor.selection {
        draw_box(
            &mut gizmos,
            selection.min.as_vec3() - Vec3::splat(0.02),
            (selection.max + IVec3::ONE).as_vec3() + Vec3::splat(0.02),
            Color::srgb(1.0, 0.85, 0.2),
        );
    }

    if let Some(preview) = editor.mask_preview {
        draw_box(
            &mut gizmos,
            preview.min.as_vec3() - Vec3::splat(0.015),
            (preview.max + IVec3::ONE).as_vec3() + Vec3::splat(0.015),
            Color::srgb(0.35, 0.92, 1.0),
        );
    }

    if !editor.mask.is_empty() {
        if let Some(bounds) = editor.mask.bounds() {
            draw_box(
                &mut gizmos,
                bounds.min.as_vec3() - Vec3::splat(0.04),
                (bounds.max + IVec3::ONE).as_vec3() + Vec3::splat(0.04),
                Color::srgb(0.85, 0.35, 1.0),
            );
        }
    }

    if !gate.pointer_over_ui && !gizmo.over_gizmo && !gizmo.dragging && !editor.dragging_any_light() {
        if let Some(hit) = editor.last_hit {
            let cell = crate::tools::cursor_cell(&editor, hit);
            let min = cell.as_vec3() - Vec3::splat(0.035);
            let max = (cell + IVec3::ONE).as_vec3() + Vec3::splat(0.035);
            // Black halo under a bright cyan outline reads against any material.
            draw_box(
                &mut gizmos,
                min - Vec3::splat(0.018),
                max + Vec3::splat(0.018),
                Color::srgba(0.0, 0.0, 0.0, 0.95),
            );
            draw_box(&mut gizmos, min, max, Color::srgb(0.2, 0.95, 1.0));
            let centre = cell.as_vec3() + Vec3::splat(0.5);
            for axis in [Vec3::X, Vec3::Y, Vec3::Z] {
                gizmos.line(
                    centre - axis * 0.22,
                    centre + axis * 0.22,
                    Color::srgb(0.8, 1.0, 1.0),
                );
            }
        }
    }

    // Extrude preview: the connected face region plus the volume the drag
    // would add (positive distance) or carve (negative distance).
    if let Some((_, normal)) = editor.extrude_anchor {
        if !editor.extrude_region.is_empty() {
            let mut min = editor.extrude_region[0];
            let mut max = editor.extrude_region[0];
            for cell in &editor.extrude_region {
                min = min.min(*cell);
                max = max.max(*cell);
            }
            draw_box(
                &mut gizmos,
                min.as_vec3() - Vec3::splat(0.02),
                (max + IVec3::ONE).as_vec3() + Vec3::splat(0.02),
                Color::srgb(0.35, 0.9, 1.0),
            );
            if editor.extrude_distance != 0 {
                let offset = normal * editor.extrude_distance;
                let color = if editor.extrude_distance > 0 {
                    Color::srgb(0.4, 1.0, 0.55)
                } else {
                    Color::srgb(1.0, 0.35, 0.3)
                };
                draw_box(
                    &mut gizmos,
                    (min + offset).as_vec3() - Vec3::splat(0.02),
                    (max + IVec3::ONE + offset).as_vec3() + Vec3::splat(0.02),
                    color,
                );
            }
        }
    }

    if let (Some(anchor), Some(hit)) = (editor.line_anchor, editor.last_hit) {
        gizmos.line(
            anchor.as_vec3() + Vec3::splat(0.5),
            target_cell(hit).as_vec3() + Vec3::splat(0.5),
            Color::srgb(0.95, 0.85, 0.3),
        );
    }

    // Light markers: crosshair on the overlay layer; the emissive cube itself
    // is a mesh entity synchronised by the light-marker system.
    for light in &editor.lights {
        let centre = light.position_vec();
        let color = Color::srgb(
            light.tint[0] as f32 / 255.0,
            light.tint[1] as f32 / 255.0,
            light.tint[2] as f32 / 255.0,
        );
        let alpha = if light.enabled { 1.0 } else { 0.3 };
        let color = color.with_alpha(alpha);
        for axis in [Vec3::X, Vec3::Y, Vec3::Z] {
            gizmos.line(centre - axis * 0.55, centre + axis * 0.55, color);
        }
        draw_box(
            &mut gizmos,
            centre - Vec3::splat(0.18),
            centre + Vec3::splat(0.18),
            color,
        );
    }
}
