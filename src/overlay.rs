//! Viewport overlays drawn with Bevy gizmos: floor grid, volume box, mirror
//! planes, selection/mask bounds and the hover cell. These are chrome only —
//! never part of the document, never exported.

use crate::gizmo::GizmoState;
use crate::lights::FRONT_LAYER;
use crate::state::{Editor, MaskMode, Tool, UiGate};
use bevy::camera::visibility::RenderLayers;
use bevy::prelude::*;
use glam::{IVec3, Mat3};
use voxpad_core::picking::Hit;
use voxpad_core::sculpt::SculptMode;
use voxpad_core::select::AabbSel;

#[derive(Default, Reflect, GizmoConfigGroup)]
pub struct OverlayGizmos;

/// Fixed-size player stand-in beside the volume (16 wide × 32 tall × 8 deep
/// voxels; 32 voxels = 2 m). Chrome only, never part of the document.
#[derive(Component)]
pub struct PlayerScaleBox;

/// The player is 2 m = 32 voxels tall; keep these world units fixed for every
/// workspace volume so the reference never lies.
pub const PLAYER_SCALE: Vec3 = Vec3::new(16.0, 32.0, 8.0);
const PLAYER_GAP: f32 = 4.0;

/// Bounds of the stand-in: on the floor, beyond the +X face, centred in Z.
pub fn player_scale_bounds(dims: [u16; 3]) -> (Vec3, Vec3) {
    let x0 = dims[0] as f32 + PLAYER_GAP;
    let z0 = (dims[2] as f32 - PLAYER_SCALE.z) * 0.5;
    (
        Vec3::new(x0, 0.0, z0),
        Vec3::new(
            x0 + PLAYER_SCALE.x,
            PLAYER_SCALE.y,
            z0 + PLAYER_SCALE.z,
        ),
    )
}

/// Marching-ants selection outline. Rendered by the front camera (layer 4) so
/// it stays visible inside geometry, with a dashed style the config animates.
#[derive(Default, Reflect, GizmoConfigGroup)]
pub struct SelectionGizmos;

/// Bisect pivot + cut line, drawn by the front camera for visibility.
#[derive(Default, Reflect, GizmoConfigGroup)]
pub struct BisectGizmos;

#[derive(Component)]
pub struct BisectQuad;

/// Cached crease edges for the current selection, rebuilt only when the
/// selection revision changes.
#[derive(Resource, Default)]
pub struct SelectionOutline {
    revision: u64,
    edges: Vec<[Vec3; 2]>,
    /// Used when the set is too large to outline; falls back to its bounds.
    fallback: Option<AabbSel>,
}

const MAX_OUTLINE_CELLS: usize = 50_000;
const MAX_ANT_EDGES: usize = 20_000;

pub fn configure_overlay_gizmos(mut store: ResMut<GizmoConfigStore>) {
    let (config, _) = store.config_mut::<OverlayGizmos>();
    config.render_layers = RenderLayers::layer(3);
    config.line.width = 1.5;

    let (config, _) = store.config_mut::<SelectionGizmos>();
    config.render_layers = RenderLayers::layer(FRONT_LAYER);
    config.line.width = 2.5;
    config.line.style = GizmoLineStyle::Dashed {
        gap_scale: 2.0,
        line_scale: 2.0,
    };

    let (config, _) = store.config_mut::<BisectGizmos>();
    config.render_layers = RenderLayers::layer(FRONT_LAYER);
    config.line.width = 2.5;
}

pub fn setup_bisect_quad(
    mut commands: Commands,
    mut meshes: ResMut<Assets<Mesh>>,
    mut materials: ResMut<Assets<StandardMaterial>>,
) {
    let material = materials.add(StandardMaterial {
        base_color: Color::srgba(1.0, 0.16, 0.10, 0.20),
        unlit: true,
        alpha_mode: AlphaMode::Blend,
        cull_mode: None,
        ..default()
    });
    commands.spawn((
        Mesh3d(meshes.add(Rectangle::new(1.0, 1.0))),
        MeshMaterial3d(material),
        Transform::IDENTITY,
        Visibility::Hidden,
        RenderLayers::layer(3),
        BisectQuad,
    ));
}

pub fn sync_bisect_quad(
    editor: Res<Editor>,
    mut quads: Query<(&mut Transform, &mut Visibility), With<BisectQuad>>,
) {
    let preview = if editor.tool == Tool::Sculpt && editor.sculpt_mode == SculptMode::Bisect {
        editor.bisect.preview.as_ref()
    } else {
        None
    };
    for (mut transform, mut visibility) in &mut quads {
        if let Some(preview) = preview {
            // Keep the basis right-handed for Quat::from_mat3; the discard
            // side only decides which way the half-plane is offset.
            let up = preview.plane.normal.cross(preview.u);
            let side = if up.dot(preview.v) < 0.0 { -1.0 } else { 1.0 };
            let basis = Mat3::from_cols(preview.u, up, preview.plane.normal);
            transform.rotation = Quat::from_mat3(&basis);
            transform.translation = preview.pivot + up * (side * preview.extent * 0.5);
            transform.scale = Vec3::new(preview.half_span * 2.0, preview.extent, 1.0);
            *visibility = Visibility::Visible;
        } else {
            *visibility = Visibility::Hidden;
        }
    }
}

pub fn animate_selection_gizmos(time: Res<Time>, mut store: ResMut<GizmoConfigStore>) {
    let (config, _) = store.config_mut::<SelectionGizmos>();
    config.line.animation_offset = (time.elapsed_secs() * 6.0) % 2.0;
}

pub fn setup_player_scale(
    mut commands: Commands,
    mut meshes: ResMut<Assets<Mesh>>,
    mut materials: ResMut<Assets<StandardMaterial>>,
) {
    let material = materials.add(StandardMaterial {
        base_color: Color::srgba(0.55, 0.78, 1.0, 0.08),
        unlit: true,
        alpha_mode: AlphaMode::Blend,
        cull_mode: None,
        ..default()
    });
    commands.spawn((
        Mesh3d(meshes.add(Cuboid::new(1.0, 1.0, 1.0))),
        MeshMaterial3d(material),
        Transform::IDENTITY,
        Visibility::Hidden,
        RenderLayers::layer(3),
        PlayerScaleBox,
    ));
}

pub fn sync_player_scale(
    editor: Res<Editor>,
    mut boxes: Query<(&mut Transform, &mut Visibility), With<PlayerScaleBox>>,
) {
    let (min, max) = player_scale_bounds(editor.layers.dims());
    let centre = (min + max) * 0.5;
    let size = max - min;
    for (mut transform, mut visibility) in &mut boxes {
        transform.translation = centre;
        transform.scale = size;
        *visibility = if editor.show_player_scale {
            Visibility::Visible
        } else {
            Visibility::Hidden
        };
    }
}

pub fn update_selection_outline(editor: Res<Editor>, mut outline: ResMut<SelectionOutline>) {
    if outline.revision == editor.selection_revision {
        return;
    }
    outline.revision = editor.selection_revision;
    outline.edges.clear();
    outline.fallback = None;

    let Some(selection) = &editor.selection else {
        return;
    };
    if selection.is_empty() {
        return;
    }
    if selection.len() > MAX_OUTLINE_CELLS {
        outline.fallback = selection.bounds();
        return;
    }
    let edges = selection.outline_edges();
    if edges.len() > MAX_ANT_EDGES {
        outline.fallback = selection.bounds();
    } else {
        outline.edges = edges
            .into_iter()
            .map(|(start, end)| [start.as_vec3(), end.as_vec3()])
            .collect();
    }
}

fn draw_box<G: GizmoConfigGroup>(
    gizmos: &mut Gizmos<G>,
    min: Vec3,
    max: Vec3,
    color: Color,
) {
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
    mut ants: Gizmos<SelectionGizmos>,
    mut bisect: Gizmos<BisectGizmos>,
    outline: Res<SelectionOutline>,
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

    // Player stand-in: fixed 16 × 32 × 8 beside the volume, on the floor.
    if editor.show_player_scale {
        let (min, max) = player_scale_bounds(dims);
        draw_box(&mut gizmos, min, max, Color::srgba(0.55, 0.8, 1.0, 0.9));
    }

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

    // Marching ants: crease edges of the true selection set, or its bounds
    // when the set is too large to outline cheaply.
    let ant_color = Color::srgb(1.0, 0.85, 0.2);
    if let Some(bounds) = outline.fallback {
        draw_box(
            &mut ants,
            bounds.min.as_vec3() - Vec3::splat(0.02),
            (bounds.max + IVec3::ONE).as_vec3() + Vec3::splat(0.02),
            ant_color,
        );
    }
    for [start, end] in &outline.edges {
        ants.line(*start, *end, ant_color);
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

    // Brush-size indicator: a wire sphere matching the affected footprint.
    if !gate.pointer_over_ui
        && !gizmo.over_gizmo
        && !gizmo.dragging
        && !editor.dragging_any_light()
    {
        if let Some(hit) = editor.last_hit {
            if let Some((center, radius, color)) = brush_indicator(&editor, hit) {
                draw_wire_sphere(&mut gizmos, center, radius, color);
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

    // Bisect: cut line + pivot marker on the front camera; the red discard
    // half-plane is the translucent quad mesh.
    if editor.tool == Tool::Sculpt && editor.sculpt_mode == SculptMode::Bisect {
        if let Some(preview) = &editor.bisect.preview {
            bisect.line(
                preview.line.0,
                preview.line.1,
                Color::srgb(1.0, 0.92, 0.86),
            );
            for axis in [Vec3::X, Vec3::Y, Vec3::Z] {
                bisect.line(
                    preview.pivot - axis * 0.6,
                    preview.pivot + axis * 0.6,
                    Color::srgb(1.0, 0.35, 0.25),
                );
            }
        }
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

fn brush_indicator(editor: &Editor, hit: Hit) -> Option<(Vec3, f32, Color)> {
    let brush_color = Color::srgba(0.2, 0.95, 1.0, 0.85);
    let (cell, radius, color) = match editor.tool {
        Tool::Brush => (
            crate::tools::cursor_cell(editor, hit),
            editor.brush_radius.saturating_sub(1),
            brush_color,
        ),
        Tool::Eraser | Tool::Paint => (
            if hit.hit_voxel {
                hit.cell
            } else {
                hit.cell + hit.normal
            },
            editor.brush_radius.saturating_sub(1),
            brush_color,
        ),
        Tool::Mask if editor.mask_mode == MaskMode::Brush => (
            crate::tools::cursor_cell(editor, hit),
            editor.mask_radius.saturating_sub(1),
            Color::srgba(0.85, 0.35, 1.0, 0.85),
        ),
        Tool::Sculpt if editor.sculpt_mode != SculptMode::Bisect => (
            hit.cell,
            editor.sculpt_params.radius_clamped(),
            Color::srgba(0.45, 1.0, 0.5, 0.85),
        ),
        _ => return None,
    };
    if radius == 0 {
        return None;
    }
    Some((
        cell.as_vec3() + Vec3::splat(0.5),
        radius as f32 + 0.5,
        color,
    ))
}

fn draw_wire_sphere<G: GizmoConfigGroup>(
    gizmos: &mut Gizmos<G>,
    center: Vec3,
    radius: f32,
    color: Color,
) {
    const SEGMENTS: usize = 32;
    for index in 0..SEGMENTS {
        let a0 = index as f32 / SEGMENTS as f32 * std::f32::consts::TAU;
        let a1 = (index + 1) as f32 / SEGMENTS as f32 * std::f32::consts::TAU;
        let (s0, c0) = a0.sin_cos();
        let (s1, c1) = a1.sin_cos();
        for (p0, p1) in [
            (
                Vec3::new(c0, s0, 0.0),
                Vec3::new(c1, s1, 0.0),
            ),
            (
                Vec3::new(c0, 0.0, s0),
                Vec3::new(c1, 0.0, s1),
            ),
            (
                Vec3::new(0.0, c0, s0),
                Vec3::new(0.0, c1, s1),
            ),
        ] {
            gizmos.line(center + p0 * radius, center + p1 * radius, color);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn player_scale_is_fixed_and_outside_every_volume() {
        for dims in [
            [32u16, 32, 32],
            [64, 64, 64],
            [128, 64, 256],
            [512, 512, 512],
        ] {
            let (min, max) = player_scale_bounds(dims);
            let size = max - min;
            assert!((size - PLAYER_SCALE).abs().max_element() < 1e-6);
            assert!(min.x >= dims[0] as f32 + PLAYER_GAP - 1e-6);
            assert_eq!(min.y, 0.0);
            assert_eq!(max.y, 32.0);
            // Centred on the volume's Z extent.
            assert!(((min.z + max.z) * 0.5 - dims[2] as f32 * 0.5).abs() < 1e-6);
        }
    }
}
