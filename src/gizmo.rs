//! Orientation view cube in the middle of the viewport (second orthographic
//! camera on its own render layer). Drag to orbit; click a face, edge or
//! corner to align the main camera with that world direction. The cube fades
//! when the origin is occluded by geometry.

use crate::state::{Editor, UiGate};
use bevy::camera::visibility::RenderLayers;
use bevy::camera::{ScalingMode, Viewport};
use bevy::core_pipeline::tonemapping::{DebandDither, Tonemapping};
use bevy::prelude::*;
use bevy::window::PrimaryWindow;
use bevy_panorbit_camera::PanOrbitCamera;
use glam::IVec3;
use std::f32::consts::{FRAC_PI_2, PI};
use voxpad_core::picking::pick_with;

const GIZMO_LAYER: usize = 1;
const GIZMO_SIZE: f32 = 120.0;
const CUBE_SIZE: f32 = 1.3;
const CUBE_OFFSET: f32 = 0.66;
const CUBE_HALF: f32 = 0.72;
const DRAG_SLOP: f32 = 3.0;
const DRAG_SENSITIVITY: f32 = 0.012;

#[derive(Component)]
pub struct GizmoCamera;

#[derive(Resource)]
pub struct GizmoState {
    pub rect: Option<Rect>,
    pub over_gizmo: bool,
    pub dragging: bool,
    press_cursor: Vec2,
    last_cursor: Vec2,
    moved: bool,
    face_materials: [Handle<StandardMaterial>; 6],
    base_colors: [[f32; 3]; 6],
    pub hover_faces: [bool; 6],
    pub occluded: bool,
}

fn face_layout() -> [(Vec3, Quat); 6] {
    [
        (
            Vec3::X * CUBE_OFFSET,
            Quat::from_axis_angle(Vec3::Y, FRAC_PI_2),
        ),
        (
            -Vec3::X * CUBE_OFFSET,
            Quat::from_axis_angle(Vec3::Y, -FRAC_PI_2),
        ),
        (
            Vec3::Y * CUBE_OFFSET,
            Quat::from_axis_angle(Vec3::X, -FRAC_PI_2),
        ),
        (
            -Vec3::Y * CUBE_OFFSET,
            Quat::from_axis_angle(Vec3::X, FRAC_PI_2),
        ),
        (Vec3::Z * CUBE_OFFSET, Quat::IDENTITY),
        (
            -Vec3::Z * CUBE_OFFSET,
            Quat::from_axis_angle(Vec3::Y, PI),
        ),
    ]
}

pub fn setup_gizmo(
    mut commands: Commands,
    mut meshes: ResMut<Assets<Mesh>>,
    mut materials: ResMut<Assets<StandardMaterial>>,
) {
    commands.spawn((
        Camera3d::default(),
        Camera {
            order: 1,
            clear_color: ClearColorConfig::None,
            viewport: Some(Viewport {
                physical_position: UVec2::ZERO,
                physical_size: UVec2::splat(GIZMO_SIZE as u32),
                depth: 0.0..1.0,
            }),
            ..default()
        },
        Projection::Orthographic(OrthographicProjection {
            scaling_mode: ScalingMode::FixedVertical {
                viewport_height: 2.0,
            },
            ..OrthographicProjection::default_3d()
        }),
        Transform::from_translation(Vec3::Z * 5.0).looking_at(Vec3::ZERO, Vec3::Y),
        RenderLayers::layer(GIZMO_LAYER),
        Tonemapping::None,
        DebandDither::Disabled,
        GizmoCamera,
    ));

    let base_colors = [
        [1.0, 0.30, 0.30],  // +X
        [0.45, 0.12, 0.12], // -X
        [0.35, 1.0, 0.45],  // +Y
        [0.12, 0.45, 0.18], // -Y
        [0.38, 0.62, 1.0],  // +Z
        [0.12, 0.22, 0.45], // -Z
    ];
    let mut face_materials = Vec::with_capacity(6);
    for color in base_colors {
        face_materials.push(materials.add(StandardMaterial {
            base_color: Color::srgb(color[0], color[1], color[2]),
            unlit: true,
            alpha_mode: AlphaMode::Opaque,
            ..default()
        }));
    }
    let quad = meshes.add(Rectangle::new(CUBE_SIZE, CUBE_SIZE));
    for (index, (position, rotation)) in face_layout().into_iter().enumerate() {
        commands.spawn((
            Mesh3d(quad.clone()),
            MeshMaterial3d(face_materials[index].clone()),
            Transform {
                translation: position,
                rotation,
                scale: Vec3::ONE,
            },
            RenderLayers::layer(GIZMO_LAYER),
        ));
    }

    commands.insert_resource(GizmoState {
        rect: None,
        over_gizmo: false,
        dragging: false,
        press_cursor: Vec2::ZERO,
        last_cursor: Vec2::ZERO,
        moved: false,
        face_materials: [
            face_materials[0].clone(),
            face_materials[1].clone(),
            face_materials[2].clone(),
            face_materials[3].clone(),
            face_materials[4].clone(),
            face_materials[5].clone(),
        ],
        base_colors,
        hover_faces: [false; 6],
        occluded: false,
    });
}

pub fn update_gizmo_viewport(
    windows: Query<&Window, With<PrimaryWindow>>,
    mut cameras: Query<&mut Camera, With<GizmoCamera>>,
    mut state: ResMut<GizmoState>,
    gate: Res<UiGate>,
) {
    let Ok(window) = windows.single() else {
        return;
    };
    let Ok(mut camera) = cameras.single_mut() else {
        return;
    };
    let scale = window.scale_factor().max(0.01);
    let size_phys = (GIZMO_SIZE * scale).round() as u32;
    let width = window.physical_width();
    let height = window.physical_height();

    // Top-right inside the canvas (not the whole window: the side panels eat
    // space). The gate rect is in egui points from the previous frame.
    let (centre_x, centre_y) = if gate.canvas_rect.width() > 1.0 && gate.canvas_rect.height() > 1.0
    {
        (
            gate.canvas_rect.right() - GIZMO_SIZE * 0.5 - 14.0,
            gate.canvas_rect.top() + GIZMO_SIZE * 0.5 + 14.0,
        )
    } else {
        (
            width as f32 / scale - GIZMO_SIZE * 0.5 - 14.0,
            GIZMO_SIZE * 0.5 + 14.0,
        )
    };
    let x = ((centre_x * scale).round() as i64 - size_phys as i64 / 2).max(0) as u32;
    let y = ((centre_y * scale).round() as i64 - size_phys as i64 / 2).max(0) as u32;
    let x = x.min(width.saturating_sub(size_phys));
    let y = y.min(height.saturating_sub(size_phys));
    camera.viewport = Some(Viewport {
        physical_position: UVec2::new(x, y),
        physical_size: UVec2::splat(size_phys.min(width).min(height)),
        depth: 0.0..1.0,
    });

    let logical_min = Vec2::new(x as f32 / scale, y as f32 / scale);
    let rect = Rect::from_corners(logical_min, logical_min + Vec2::splat(GIZMO_SIZE));
    state.rect = Some(rect);
    state.over_gizmo = window
        .cursor_position()
        .is_some_and(|cursor| rect.contains(cursor));
}

pub fn sync_gizmo_camera(
    main: Query<&Transform, (With<PanOrbitCamera>, Without<GizmoCamera>)>,
    mut gizmo: Query<&mut Transform, With<GizmoCamera>>,
) {
    let Ok(main) = main.single() else {
        return;
    };
    let Ok(mut camera) = gizmo.single_mut() else {
        return;
    };
    camera.rotation = main.rotation;
    camera.translation = camera.rotation * Vec3::Z * 5.0;
}

fn ray_cube(origin: Vec3, direction: Vec3, half: f32) -> Option<(f32, Vec3)> {
    let mut t_min = f32::NEG_INFINITY;
    let mut t_max = f32::INFINITY;
    for axis in 0..3 {
        let o = origin[axis];
        let d = direction[axis];
        let lo = -half;
        let hi = half;
        if d.abs() < 1e-6 {
            if o < lo || o > hi {
                return None;
            }
        } else {
            let inv = 1.0 / d;
            let t1 = (lo - o) * inv;
            let t2 = (hi - o) * inv;
            let (near, far) = if t1 < t2 { (t1, t2) } else { (t2, t1) };
            t_min = t_min.max(near);
            t_max = t_max.min(far);
            if t_min > t_max {
                return None;
            }
        }
    }
    if t_max < 0.0 {
        return None;
    }
    let t = if t_min >= 0.0 { t_min } else { 0.0 };
    Some((t, origin + direction * t))
}

pub fn gizmo_drag_system(
    windows: Query<&Window, With<PrimaryWindow>>,
    mouse: Res<ButtonInput<MouseButton>>,
    mut state: ResMut<GizmoState>,
    mut cameras: Query<&mut PanOrbitCamera>,
    gizmo_cameras: Query<(&Camera, &GlobalTransform), With<GizmoCamera>>,
) {
    let Some(cursor) = windows.single().ok().and_then(Window::cursor_position) else {
        state.dragging = false;
        return;
    };
    if mouse.just_pressed(MouseButton::Left) && state.over_gizmo {
        state.dragging = true;
        state.moved = false;
        state.press_cursor = cursor;
        state.last_cursor = cursor;
    }

    if !mouse.pressed(MouseButton::Left) {
        if state.dragging && !state.moved && mouse.just_released(MouseButton::Left) {
            align_view_from_cursor(cursor, &mut cameras, &gizmo_cameras);
        }
        state.dragging = false;
        return;
    }

    if !state.dragging {
        return;
    }
    let delta = cursor - state.last_cursor;
    state.last_cursor = cursor;
    if (cursor - state.press_cursor).length() > DRAG_SLOP {
        state.moved = true;
    }
    if !state.moved || delta.length_squared() == 0.0 {
        return;
    }
    for mut camera in &mut cameras {
        camera.target_yaw -= delta.x * DRAG_SENSITIVITY;
        camera.target_pitch = (camera.target_pitch + delta.y * DRAG_SENSITIVITY)
            .clamp(-FRAC_PI_2 + 0.05, FRAC_PI_2 - 0.05);
    }
}

fn cube_direction(hit: Vec3) -> Option<Vec3> {
    // Near a face centre only one component is extreme → face view. Near an
    // edge/corner two or three are → edge/corner view.
    let mut direction = Vec3::ZERO;
    for axis in 0..3 {
        if hit[axis].abs() >= 0.30 {
            direction[axis] = hit[axis].signum();
        }
    }
    (direction.length_squared() >= 0.5).then(|| direction.normalize())
}

fn align_view_from_cursor(
    cursor: Vec2,
    cameras: &mut Query<&mut PanOrbitCamera>,
    gizmo_cameras: &Query<(&Camera, &GlobalTransform), With<GizmoCamera>>,
) {
    let Ok((camera, transform)) = gizmo_cameras.single() else {
        return;
    };
    let Ok(ray) = camera.viewport_to_world(transform, cursor) else {
        return;
    };
    let Some((_, hit)) = ray_cube(ray.origin, *ray.direction, CUBE_HALF) else {
        return;
    };
    let Some(direction) = cube_direction(hit) else {
        return;
    };
    let yaw = direction.x.atan2(direction.z);
    let pitch = direction
        .y
        .clamp(-1.0, 1.0)
        .asin()
        .clamp(-FRAC_PI_2 + 0.05, FRAC_PI_2 - 0.05);
    for mut camera in cameras.iter_mut() {
        camera.target_yaw = yaw;
        camera.target_pitch = pitch;
    }
}

fn faces_for_direction(direction: Vec3) -> [bool; 6] {
    let mut faces = [false; 6];
    if direction.x > 0.5 {
        faces[0] = true;
    } else if direction.x < -0.5 {
        faces[1] = true;
    }
    if direction.y > 0.5 {
        faces[2] = true;
    } else if direction.y < -0.5 {
        faces[3] = true;
    }
    if direction.z > 0.5 {
        faces[4] = true;
    } else if direction.z < -0.5 {
        faces[5] = true;
    }
    faces
}

pub fn gizmo_visual_system(
    editor: Res<Editor>,
    windows: Query<&Window, With<PrimaryWindow>>,
    main: Query<(&PanOrbitCamera, &GlobalTransform), Without<GizmoCamera>>,
    gizmo_cameras: Query<(&Camera, &GlobalTransform), With<GizmoCamera>>,
    mut materials: ResMut<Assets<StandardMaterial>>,
    mut state: ResMut<GizmoState>,
) {
    // Occlusion of the main focus point fades the whole cube.
    let mut occluded = state.occluded;
    if let Ok((camera, transform)) = main.single() {
        let origin = transform.translation();
        let target = camera.focus;
        let to_target = target - origin;
        let distance = to_target.length();
        if distance >= 0.01 {
            let direction = to_target / distance;
            let dims = editor.layers.dims();
            let bounds = (
                IVec3::ZERO,
                IVec3::new(dims[0] as i32 - 1, dims[1] as i32 - 1, dims[2] as i32 - 1),
            );
            occluded = pick_with(
                |cell| editor.layers.slot_at(cell) != 0,
                bounds,
                origin,
                direction,
            )
            .is_some_and(|hit| {
                hit.hit_voxel && hit.cell.as_vec3().distance(origin) < distance - 0.75
            });
        }
    }

    // Hovering the cube highlights the faces that the click will snap to.
    let mut hover = [false; 6];
    if state.over_gizmo && !state.dragging {
        if let Some(cursor) = windows.single().ok().and_then(Window::cursor_position) {
            if let Ok((camera, transform)) = gizmo_cameras.single() {
                if let Ok(ray) = camera.viewport_to_world(transform, cursor) {
                    if let Some((_, hit)) = ray_cube(ray.origin, *ray.direction, CUBE_HALF) {
                        if let Some(direction) = cube_direction(hit) {
                            hover = faces_for_direction(direction);
                        }
                    }
                }
            }
        }
    }

    state.occluded = occluded;
    state.hover_faces = hover;
    let alpha = if occluded { 0.28 } else { 1.0 };
    for (index, handle) in state.face_materials.iter().enumerate() {
        if let Some(mut material) = materials.get_mut(handle) {
            let base = state.base_colors[index];
            let color = if hover[index] {
                [
                    base[0] + (1.0 - base[0]) * 0.62,
                    base[1] + (1.0 - base[1]) * 0.62,
                    base[2] + (1.0 - base[2]) * 0.62,
                ]
            } else {
                base
            };
            material.base_color = Color::srgba(color[0], color[1], color[2], alpha);
            material.alpha_mode = if occluded {
                AlphaMode::Blend
            } else {
                AlphaMode::Opaque
            };
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cube_click_direction_distinguishes_face_edge_and_corner() {
        let face = cube_direction(Vec3::new(0.05, 0.1, 0.66)).unwrap();
        assert!((face - Vec3::Z).length() < 1e-6);

        let edge = cube_direction(Vec3::new(0.5, 0.05, 0.66)).unwrap();
        assert!((edge - Vec3::new(1.0, 0.0, 1.0).normalize()).length() < 1e-6);

        let corner = cube_direction(Vec3::new(0.5, 0.5, 0.66)).unwrap();
        assert!((corner - Vec3::new(1.0, 1.0, 1.0).normalize()).length() < 1e-6);
    }

    #[test]
    fn ray_cube_hits_front_face_and_misses_outside() {
        let (t, hit) = ray_cube(Vec3::new(0.0, 0.0, 5.0), -Vec3::Z, 0.72).unwrap();
        assert!((t - 4.28).abs() < 1e-4);
        assert!((hit.z - 0.72).abs() < 1e-4);
        assert!(ray_cube(Vec3::new(3.0, 0.0, 5.0), -Vec3::Z, 0.72).is_none());
    }

    #[test]
    fn hover_faces_cover_face_edge_and_corner() {
        assert_eq!(
            faces_for_direction(Vec3::Z),
            [false, false, false, false, true, false]
        );
        assert_eq!(
            faces_for_direction(Vec3::new(1.0, 0.0, 1.0).normalize()),
            [true, false, false, false, true, false]
        );
        assert_eq!(
            faces_for_direction(Vec3::new(1.0, 1.0, 1.0).normalize()),
            [true, false, true, false, true, false]
        );
    }
}
