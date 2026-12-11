//! Main perspective camera (pan-orbit), AABB framing and camera gating.

use crate::state::{Editor, UiGate};
use bevy::camera::visibility::RenderLayers;
use bevy::core_pipeline::tonemapping::{DebandDither, Tonemapping};
use bevy::prelude::*;
use bevy_egui::PrimaryEguiContext;
use bevy_panorbit_camera::PanOrbitCamera;
use voxpad_core::project::CameraPose;

#[derive(Resource, Default)]
pub struct FrameRequest {
    pub pending: bool,
    pub pose: Option<CameraPose>,
}

pub fn spawn_editor_camera(mut commands: Commands, editor: Res<Editor>) {
    let dims = editor.layers.dims();
    let focus = Vec3::new(
        dims[0] as f32 * 0.5,
        dims[1] as f32 * 0.5,
        dims[2] as f32 * 0.5,
    );
    let radius = dims.iter().copied().max().unwrap_or(64) as f32 * 1.8;
    let offset = Vec3::new(1.0, 0.85, 1.0).normalize() * radius;
    commands.spawn((
        Camera3d::default(),
        Camera {
            order: 0,
            ..default()
        },
        Tonemapping::None,
        DebandDither::Disabled,
        RenderLayers::from_layers(&[0, 2]),
        Transform::from_translation(focus + offset).looking_at(focus, Vec3::Y),
        PrimaryEguiContext,
        PanOrbitCamera {
            focus,
            radius: Some(radius),
            target_focus: focus,
            target_radius: radius,
            yaw_upper_limit: None,
            yaw_lower_limit: None,
            pitch_upper_limit: Some(std::f32::consts::FRAC_PI_2 - 0.05),
            pitch_lower_limit: Some(-std::f32::consts::FRAC_PI_2 + 0.05),
            button_orbit: MouseButton::Right,
            button_pan: MouseButton::Middle,
            modifier_pan: None,
            pan_sensitivity: 1.0,
            zoom_lower_limit: 0.5,
            ..default()
        },
    ));
}

pub fn frame_view_system(
    mut request: ResMut<FrameRequest>,
    mut cameras: Query<&mut PanOrbitCamera>,
    editor: Res<Editor>,
) {
    if let Some(pose) = request.pose.take() {
        for mut camera in &mut cameras {
            let focus = Vec3::from_array(pose.target);
            camera.focus = focus;
            camera.target_focus = focus;
            camera.radius = Some(pose.radius.max(0.5));
            camera.target_radius = pose.radius.max(0.5);
        }
        return;
    }
    if !std::mem::take(&mut request.pending) {
        return;
    }
    let composite = editor.layers.composite();
    let dims = editor.layers.dims();
    let (focus, radius) = match composite.tight_bounds() {
        Some((min, max)) => {
            let min = min.as_vec3();
            let max = max.as_vec3() + Vec3::ONE;
            let center = (min + max) * 0.5;
            let extent = (max - min).max_element();
            (center, (extent * 1.7).max(6.0))
        }
        None => {
            let center = Vec3::new(
                dims[0] as f32 * 0.5,
                dims[1] as f32 * 0.5,
                dims[2] as f32 * 0.5,
            );
            let extent = dims.iter().copied().max().unwrap_or(64) as f32;
            (center, extent * 1.8)
        }
    };
    for mut camera in &mut cameras {
        camera.target_focus = focus;
        camera.target_radius = radius;
    }
}

/// Gate panorbit input against the editor's own UI hit test (egui's background
/// panels have a blind spot).
pub fn gate_camera_input_system(
    gate: Res<UiGate>,
    gizmo: Res<crate::gizmo::GizmoState>,
    mut cameras: Query<&mut PanOrbitCamera>,
) {
    let enabled = !gate.pointer_over_ui && !gizmo.over_gizmo;
    for mut camera in &mut cameras {
        camera.enabled = enabled;
    }
}

pub fn camera_pose(camera: &PanOrbitCamera, transform: &GlobalTransform) -> CameraPose {
    CameraPose {
        position: transform.translation().to_array(),
        target: camera.focus.to_array(),
        radius: camera.target_radius.max(0.5),
    }
}

/// Panorit already scales panning by orbit radius. At close zoom that still
/// feels sluggish in practice, so lift the sensitivity as the orbit radius
/// shrinks. Far/default framing keeps the library default.
pub fn adaptive_pan_system(mut cameras: Query<&mut PanOrbitCamera>) {
    for mut camera in &mut cameras {
        let radius = camera.radius.unwrap_or(camera.target_radius).max(0.5);
        camera.pan_sensitivity = (48.0 / radius).clamp(1.0, 6.0);
    }
}
