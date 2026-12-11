//! voxpad — slim Bevy/egui micro-voxel stamp editor.
//! Canonical plan: ROADMAP.md. All editable logic lives in voxpad-core.

mod camera;
mod gizmo;
mod miniview;
mod ops;
mod overlay;
mod render;
mod state;
mod tools;
mod ui;

use bevy::prelude::*;
use bevy::window::WindowResolution;
use bevy_egui::{EguiGlobalSettings, EguiPlugin};
use bevy_panorbit_camera::PanOrbitCameraPlugin;

fn main() {
    App::new()
        .add_plugins(DefaultPlugins.set(WindowPlugin {
            primary_window: Some(Window {
                title: "voxpad — Voxterra stamp editor".to_owned(),
                resolution: WindowResolution::new(1440, 900),
                ..default()
            }),
            ..default()
        }))
        .add_plugins(EguiPlugin::default())
        .insert_resource(EguiGlobalSettings {
            auto_create_primary_context: false,
            ..default()
        })
        .add_plugins(PanOrbitCameraPlugin)
        .insert_resource(ClearColor(Color::srgb(0.105, 0.115, 0.135)))
        .init_resource::<state::UiGate>()
        .insert_resource(camera::FrameRequest {
            pending: true,
            pose: None,
        })
        .insert_resource(render::RenderState {
            rebuild_all: false,
            mini_dirty: 8,
        })
        .init_resource::<render::RemeshQueue>()
        .add_systems(
            Startup,
            (
                state::setup_editor,
                camera::spawn_editor_camera,
                render::setup_render,
                gizmo::setup_gizmo,
                miniview::setup_mini_view,
            )
                .chain(),
        )
        .add_systems(
            Update,
            (
                gizmo::update_gizmo_viewport,
                gizmo::sync_gizmo_camera,
                gizmo::gizmo_drag_system,
                tools::tool_input_system,
                tools::clamp_camera_pitch,
                camera::frame_view_system,
                camera::adaptive_pan_system,
                camera::gate_camera_input_system,
                gizmo::gizmo_visual_system,
                render::remesh_system,
                render::update_hover_cursor_system,
                miniview::mini_view_tick_system,
                overlay::draw_editor_overlays,
            )
                .chain(),
        )
        .add_systems(bevy_egui::EguiPrimaryContextPass, ui::ui_system)
        .run();
}
