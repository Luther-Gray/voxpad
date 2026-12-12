//! voxpad — slim Bevy/egui micro-voxel stamp editor.
//! Canonical plan: ROADMAP.md. All editable logic lives in voxpad-core.

mod camera;
mod file_dialog;
mod gizmo;
mod lights;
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
            relight_ready: false,
            mini_dirty: 8,
            relight_pending: false,
            relight_dragging: false,
            relight_cooldown: 0.0,
        })
        .init_resource::<render::RemeshQueue>()
        .init_resource::<render::RelightCache>()
        .init_resource::<overlay::SelectionOutline>()
        .init_resource::<file_dialog::PaletteDialog>()
        .init_gizmo_group::<overlay::OverlayGizmos>()
        .init_gizmo_group::<overlay::SelectionGizmos>()
        .init_gizmo_group::<overlay::BisectGizmos>()
        .add_systems(
            Startup,
            (
                state::setup_editor,
                camera::spawn_editor_camera,
                render::setup_render,
                gizmo::setup_gizmo,
                miniview::setup_mini_view,
                overlay::configure_overlay_gizmos,
                overlay::setup_player_scale,
                overlay::setup_bisect_quad,
                lights::setup_light_markers,
            )
                .chain(),
        )
        .add_systems(
            Update,
            (
                gizmo::update_gizmo_viewport,
                gizmo::sync_gizmo_camera,
                lights::sync_front_overlay_camera,
                gizmo::gizmo_drag_system,
                lights::light_marker_input_system,
                tools::tool_input_system,
                tools::clamp_camera_pitch,
                camera::frame_view_system,
                camera::adaptive_pan_system,
                camera::gate_camera_input_system,
                gizmo::gizmo_visual_system,
                lights::sync_light_markers,
                render::relight_throttle_system,
                render::remesh_system,
                render::update_hover_cursor_system,
                miniview::mini_view_tick_system,
                overlay::update_selection_outline,
                overlay::animate_selection_gizmos,
                overlay::sync_player_scale,
                overlay::draw_editor_overlays,
            )
                .chain(),
        )
        .add_systems(
            Update,
            overlay::sync_bisect_quad.after(tools::tool_input_system),
        )
        .add_systems(bevy_egui::EguiPrimaryContextPass, ui::ui_system)
        .run();
}
