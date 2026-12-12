//! Light markers and light dragging, plus the shared front chrome camera.
//!
//! The marker cube, the XYZ drag handles and the selection ants live on render
//! layer 4, drawn by a dedicated camera that clears depth first. That keeps
//! them visible — and grabbable — even when they sit inside solid geometry.
//! The mini-viewport never sees this layer.

use crate::render::RenderState;
use crate::state::{Editor, LightAxisDrag, UiGate};
use voxpad_core::light::Light;
use bevy::camera::visibility::RenderLayers;
use bevy::core_pipeline::tonemapping::{DebandDither, Tonemapping};
use bevy::prelude::*;
use bevy::window::PrimaryWindow;
use bevy_egui::PrimaryEguiContext;
use bevy_panorbit_camera::PanOrbitCamera;
use glam::Vec3;
use std::collections::HashMap;

/// Draw order: main scene (0), view cube (1), light chrome (2).
const LIGHT_CAMERA_ORDER: isize = 2;
/// Chrome layer rendered by the front camera (light markers, selection ants).
pub const FRONT_LAYER: usize = 4;

const CUBE_SIZE: f32 = 0.34;
const AXIS_LEN: f32 = 1.5;
const AXIS_DEAD_ZONE: f32 = 0.42;
const AXIS_SHAFT_RADIUS: f32 = 0.045;
const AXIS_HEAD_RADIUS: f32 = 0.115;
const AXIS_HEAD_LEN: f32 = 0.3;
/// Pick radii are in unscaled gizmo units, like the geometry above.
const CUBE_PICK_RADIUS: f32 = 0.65;
const AXIS_PICK_RADIUS: f32 = 0.16;
/// Reject axes within ~8° of the view direction: their screen projection is
/// too short and the closest-point solution becomes unstable.
const AXIS_MIN_DENOM: f32 = 0.02;

#[derive(Component)]
pub struct FrontOverlayCamera;

#[derive(Component)]
pub struct LightMarker(pub u8);

#[derive(Component)]
pub struct LightAxis {
    pub light: u8,
    pub axis: usize,
}

#[derive(Resource)]
pub struct LightMarkers {
    cube: Handle<Mesh>,
    shaft: Handle<Mesh>,
    head: Handle<Mesh>,
    cube_material: Handle<StandardMaterial>,
    /// `[normal, highlighted][axis]`, shared across lights.
    axis_materials: [[Handle<StandardMaterial>; 3]; 2],
    entities: HashMap<u8, Entity>,
    hover_axis: Option<(u8, usize)>,
}

pub fn setup_light_markers(
    mut commands: Commands,
    mut meshes: ResMut<Assets<Mesh>>,
    mut materials: ResMut<Assets<StandardMaterial>>,
) {
    // These markers are editor chrome, not scene content: they follow the light
    // in world space but must never be hidden behind voxels.
    commands.spawn((
        Camera3d::default(),
        Camera {
            order: LIGHT_CAMERA_ORDER,
            clear_color: ClearColorConfig::None,
            ..default()
        },
        Tonemapping::None,
        DebandDither::Disabled,
        RenderLayers::layer(FRONT_LAYER),
        PrimaryEguiContext,
        FrontOverlayCamera,
    ));

    let cube_material = materials.add(StandardMaterial {
        base_color: Color::srgb(1.0, 0.86, 0.45),
        emissive: LinearRgba::rgb(2.4, 1.8, 0.6),
        unlit: true,
        ..default()
    });
    let axis_base = [
        [1.0, 0.34, 0.32],
        [0.38, 1.0, 0.48],
        [0.4, 0.65, 1.0],
    ];
    let mut axis_materials = [
        [Handle::default(), Handle::default(), Handle::default()],
        [Handle::default(), Handle::default(), Handle::default()],
    ];
    for (axis, color) in axis_base.into_iter().enumerate() {
        axis_materials[0][axis] = materials.add(StandardMaterial {
            base_color: Color::srgb(color[0], color[1], color[2]),
            unlit: true,
            ..default()
        });
        axis_materials[1][axis] = materials.add(StandardMaterial {
            base_color: Color::srgb(
                color[0] + (1.0 - color[0]) * 0.7,
                color[1] + (1.0 - color[1]) * 0.7,
                color[2] + (1.0 - color[2]) * 0.7,
            ),
            emissive: LinearRgba::rgb(0.6, 0.6, 0.6),
            unlit: true,
            ..default()
        });
    }

    commands.insert_resource(LightMarkers {
        cube: meshes.add(Cuboid::new(CUBE_SIZE, CUBE_SIZE, CUBE_SIZE)),
        // Unit height; scaled per axis.
        shaft: meshes.add(Cylinder::new(AXIS_SHAFT_RADIUS, 1.0)),
        head: meshes.add(Cone {
            radius: AXIS_HEAD_RADIUS,
            height: AXIS_HEAD_LEN,
        }),
        cube_material,
        axis_materials,
        entities: HashMap::new(),
        hover_axis: None,
    });
}

/// The front camera mirrors the main camera so the chrome lines up exactly;
/// only its depth buffer (and render layers) differ.
pub fn sync_front_overlay_camera(
    main: Query<&Transform, (With<PanOrbitCamera>, Without<FrontOverlayCamera>)>,
    mut light: Query<&mut Transform, With<FrontOverlayCamera>>,
) {
    let Ok(main) = main.single() else {
        return;
    };
    let Ok(mut light) = light.single_mut() else {
        return;
    };
    light.translation = main.translation;
    light.rotation = main.rotation;
}

/// Gizmo size grows with orbit distance so it stays a usable screen target
/// when zoomed out.
fn marker_scale(orbit_radius: f32) -> f32 {
    (orbit_radius / 40.0).clamp(1.0, 6.0)
}

pub fn sync_light_markers(
    mut commands: Commands,
    editor: Res<Editor>,
    mut markers: ResMut<LightMarkers>,
    cameras: Query<&PanOrbitCamera>,
    mut roots: Query<(&LightMarker, &mut Transform, &mut Visibility)>,
    mut axes: Query<(&LightAxis, &mut MeshMaterial3d<StandardMaterial>)>,
) {
    let live: std::collections::HashSet<u8> =
        editor.lights.iter().map(|light| light.id).collect();

    let stale: Vec<u8> = markers
        .entities
        .keys()
        .copied()
        .filter(|id| !live.contains(id))
        .collect();
    for id in stale {
        if let Some(entity) = markers.entities.remove(&id) {
            commands.entity(entity).despawn();
        }
    }

    for light in &editor.lights {
        if !markers.entities.contains_key(&light.id) {
            let entity = spawn_light_marker(&mut commands, &markers, light.id);
            markers.entities.insert(light.id, entity);
        }
    }

    let scale = cameras
        .iter()
        .next()
        .map(|camera| marker_scale(camera.radius.unwrap_or(camera.target_radius)))
        .unwrap_or(1.0);

    for (marker, mut transform, mut visibility) in &mut roots {
        let Some(light) = editor.lights.iter().find(|light| light.id == marker.0) else {
            continue;
        };
        transform.translation = Vec3::from_array(light.position);
        transform.scale = Vec3::splat(scale);
        *visibility = if light.enabled {
            Visibility::Visible
        } else {
            Visibility::Hidden
        };
    }

    for (axis, mut material) in &mut axes {
        let highlighted = markers.hover_axis == Some((axis.light, axis.axis));
        let handle = markers.axis_materials[usize::from(highlighted)][axis.axis].clone();
        material.0 = handle;
    }
}

fn spawn_light_marker(commands: &mut Commands, markers: &LightMarkers, id: u8) -> Entity {
    let root = commands
        .spawn((
            Transform::IDENTITY,
            Visibility::Visible,
            RenderLayers::layer(FRONT_LAYER),
            LightMarker(id),
        ))
        .id();
    let shaft_len = AXIS_LEN - AXIS_DEAD_ZONE - AXIS_HEAD_LEN;
    commands.entity(root).with_children(|parent| {
        parent.spawn((
            Mesh3d(markers.cube.clone()),
            MeshMaterial3d(markers.cube_material.clone()),
            RenderLayers::layer(FRONT_LAYER),
        ));
        for axis in 0..3 {
            let direction = axis_direction(axis);
            let rotation = Quat::from_rotation_arc(Vec3::Y, direction);
            parent.spawn((
                Mesh3d(markers.shaft.clone()),
                MeshMaterial3d(markers.axis_materials[0][axis].clone()),
                Transform {
                    translation: direction * (AXIS_DEAD_ZONE + shaft_len * 0.5),
                    rotation,
                    scale: Vec3::new(1.0, shaft_len, 1.0),
                },
                RenderLayers::layer(FRONT_LAYER),
                LightAxis { light: id, axis },
            ));
            parent.spawn((
                Mesh3d(markers.head.clone()),
                MeshMaterial3d(markers.axis_materials[0][axis].clone()),
                Transform {
                    translation: direction * (AXIS_LEN - AXIS_HEAD_LEN * 0.5),
                    rotation,
                    scale: Vec3::ONE,
                },
                RenderLayers::layer(FRONT_LAYER),
                LightAxis { light: id, axis },
            ));
        }
    });
    root
}

fn axis_direction(axis: usize) -> Vec3 {
    match axis {
        0 => Vec3::X,
        1 => Vec3::Y,
        _ => Vec3::Z,
    }
}

fn ray_point_distance(origin: Vec3, direction: Vec3, point: Vec3) -> Option<f32> {
    let to_point = point - origin;
    let t = to_point.dot(direction);
    if t <= 0.0 {
        return None;
    }
    Some((to_point - direction * t).length())
}

/// Closest approach between the cursor ray and the (unit-direction) axis line
/// through `axis_origin`. Returns the axis parameter and the miss distance.
fn closest_point_on_axis(
    ray_origin: Vec3,
    ray_dir: Vec3,
    axis_origin: Vec3,
    axis_dir: Vec3,
) -> Option<(f32, f32)> {
    let w0 = ray_origin - axis_origin;
    let b = ray_dir.dot(axis_dir);
    let denom = 1.0 - b * b;
    if denom < AXIS_MIN_DENOM {
        return None;
    }
    let d = ray_dir.dot(w0);
    let e = axis_dir.dot(w0);
    let s = (b * e - d) / denom;
    let t = (e - b * d) / denom;
    if s <= 0.0 {
        return None;
    }
    let closest = ray_origin + ray_dir * s;
    let on_axis = axis_origin + axis_dir * t;
    Some((t, closest.distance(on_axis)))
}

struct AxisHit {
    light: u8,
    axis: usize,
    param: f32,
}

fn find_axis_hit(lights: &[Light], origin: Vec3, direction: Vec3, scale: f32) -> Option<AxisHit> {
    let mut best: Option<(AxisHit, f32)> = None;
    for light in lights.iter().filter(|light| light.enabled) {
        let centre = light.position_vec();
        for axis in 0..3 {
            let Some((param, distance)) =
                closest_point_on_axis(origin, direction, centre, axis_direction(axis))
            else {
                continue;
            };
            if param < AXIS_DEAD_ZONE * scale || param > AXIS_LEN * scale {
                continue;
            }
            if distance > AXIS_PICK_RADIUS * scale {
                continue;
            }
            let better = best
                .as_ref()
                .is_none_or(|(_, best_distance)| distance < *best_distance);
            if better {
                best = Some((
                    AxisHit {
                        light: light.id,
                        axis,
                        param,
                    },
                    distance,
                ));
            }
        }
    }
    best.map(|(hit, _)| hit)
}

#[allow(clippy::too_many_arguments)]
pub fn light_marker_input_system(
    mut editor: ResMut<Editor>,
    gate: Res<UiGate>,
    gizmo: Res<crate::gizmo::GizmoState>,
    mouse: Res<ButtonInput<MouseButton>>,
    windows: Query<&Window, With<PrimaryWindow>>,
    cameras: Query<(&Camera, &GlobalTransform, &PanOrbitCamera)>,
    mut render: ResMut<RenderState>,
    mut markers: ResMut<LightMarkers>,
) {
    let Some(cursor) = windows.single().ok().and_then(Window::cursor_position) else {
        markers.hover_axis = None;
        return;
    };
    let Ok((camera, transform, orbit)) = cameras.single() else {
        return;
    };
    let Ok(ray) = camera.viewport_to_world(transform, cursor) else {
        return;
    };
    let scale = marker_scale(orbit.radius.unwrap_or(orbit.target_radius));

    if !mouse.pressed(MouseButton::Left)
        && (editor.dragging_light.is_some() || editor.light_axis_drag.is_some())
    {
        editor.dragging_light = None;
        editor.light_axis_drag = None;
        markers.hover_axis = None;
        render.relight_dragging = false;
        render.relight_pending = true;
    }

    // Axis drag: move along one world axis only.
    if let Some(drag) = editor.light_axis_drag {
        if !mouse.pressed(MouseButton::Left) {
            return;
        }
        markers.hover_axis = Some((drag.id, drag.axis));
        let axis = axis_direction(drag.axis);
        let Some((param, _)) = closest_point_on_axis(ray.origin, *ray.direction, drag.start, axis)
        else {
            return;
        };
        let position = drag.start + axis * (param - drag.param);
        if let Some(light) = editor.lights.iter_mut().find(|light| light.id == drag.id) {
            light.position = position.to_array();
            render.relight_pending = true;
            render.relight_dragging = true;
        }
        return;
    }

    // Free drag: slide the light on the view plane through its current centre.
    if let Some(id) = editor.dragging_light {
        if !mouse.pressed(MouseButton::Left) {
            return;
        }
        let normal = *ray.direction;
        let origin = ray.origin;
        let denom = normal.dot(editor.light_drag_normal);
        if denom.abs() > 1e-5 {
            let t = (editor.light_drag_point - origin).dot(editor.light_drag_normal) / denom;
            if t > 0.0 {
                let hit = origin + normal * t;
                let position = hit + editor.light_drag_offset;
                if let Some(light) = editor.lights.iter_mut().find(|light| light.id == id) {
                    light.position = position.to_array();
                    render.relight_pending = true;
                    render.relight_dragging = true;
                }
            }
        }
        return;
    }

    let blocked = gate.pointer_over_ui || gizmo.over_gizmo || gizmo.dragging;
    if blocked {
        markers.hover_axis = None;
        return;
    }

    let axis_hit = find_axis_hit(&editor.lights, ray.origin, *ray.direction, scale);
    markers.hover_axis = axis_hit.as_ref().map(|hit| (hit.light, hit.axis));

    if !mouse.just_pressed(MouseButton::Left) {
        return;
    }

    if let Some(hit) = axis_hit {
        let Some(light) = editor.lights.iter().find(|light| light.id == hit.light) else {
            return;
        };
        editor.light_axis_drag = Some(LightAxisDrag {
            id: hit.light,
            axis: hit.axis,
            start: light.position_vec(),
            param: hit.param,
        });
        editor.dragging_light = None;
        render.relight_dragging = true;
        render.relight_pending = true;
        return;
    }

    let mut best: Option<(u8, f32, Vec3)> = None;
    for light in editor.lights.iter().filter(|light| light.enabled) {
        let point = light.position_vec();
        if let Some(distance) = ray_point_distance(ray.origin, *ray.direction, point) {
            if distance <= CUBE_PICK_RADIUS * scale
                && best.is_none_or(|(_, best_distance, _)| distance < best_distance)
            {
                best = Some((light.id, distance, point));
            }
        }
    }
    let Some((id, _, point)) = best else {
        return;
    };
    let normal = *ray.direction;
    let denom = normal.dot(normal);
    if denom < 1e-5 {
        return;
    }
    let t = (point - ray.origin).dot(normal) / denom;
    if t <= 0.0 {
        return;
    }
    let hit = ray.origin + normal * t;
    editor.dragging_light = Some(id);
    markers.hover_axis = None;
    editor.light_drag_normal = normal;
    editor.light_drag_point = point;
    editor.light_drag_offset = point - hit;
    render.relight_dragging = true;
    render.relight_pending = true;
}

pub fn add_light_at_focus(editor: &mut Editor, focus: [f32; 3]) -> Result<u8, String> {
    editor
        .add_light_at(focus)
        .ok_or_else(|| "Light cap reached (8 lights per project).".to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn axis_closest_point_tracks_the_cursor() {
        // Looking down -Z at the X axis, offset along +Y.
        let (param, distance) = closest_point_on_axis(
            Vec3::new(0.8, 0.5, 5.0),
            Vec3::NEG_Z,
            Vec3::ZERO,
            Vec3::X,
        )
        .unwrap();
        assert!((param - 0.8).abs() < 1e-5);
        assert!((distance - 0.5).abs() < 1e-5);
    }

    #[test]
    fn axis_parallel_to_view_is_rejected() {
        assert!(
            closest_point_on_axis(Vec3::new(0.0, 0.0, 5.0), Vec3::NEG_Z, Vec3::ZERO, Vec3::Z)
                .is_none()
        );
    }

    #[test]
    fn axis_hits_respect_the_scaled_handle() {
        let lights = [Light {
            position: [0.0, 0.0, 0.0],
            ..Light::default()
        }];
        // Mid-handle on +X at scale 2.
        let hit = find_axis_hit(&lights, Vec3::new(2.0, 0.1, 5.0), Vec3::NEG_Z, 2.0)
            .expect("handle should be hittable");
        assert_eq!((hit.light, hit.axis), (0, 0));
        // Near the hub (inside the dead zone) the cube owns the click.
        assert!(find_axis_hit(&lights, Vec3::new(0.5, 0.0, 5.0), Vec3::NEG_Z, 2.0).is_none());
        // Outside the (scaled) shaft radius.
        assert!(find_axis_hit(&lights, Vec3::new(2.0, 0.4, 5.0), Vec3::NEG_Z, 2.0).is_none());
        // Past the arrow tip.
        assert!(find_axis_hit(&lights, Vec3::new(3.2, 0.0, 5.0), Vec3::NEG_Z, 2.0).is_none());
    }

    #[test]
    fn marker_scale_stays_readable_across_zoom() {
        assert_eq!(marker_scale(10.0), 1.0);
        assert!(marker_scale(120.0) > 2.5);
        assert_eq!(marker_scale(1000.0), 6.0);
    }
}
