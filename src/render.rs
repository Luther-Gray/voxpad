//! Chunk mesh rendering: deterministic dirty queue, per-frame cap 128, one
//! Bevy mesh entity per chunk, vertex-colored unlit material.

use crate::state::Editor;
use bevy::asset::RenderAssetUsages;
use bevy::camera::visibility::RenderLayers;
use bevy::mesh::{Indices, PrimitiveTopology};
use bevy::prelude::*;
use glam::IVec3;
use std::collections::{HashMap, HashSet, VecDeque};
use voxpad_core::mesh::{build_arrays, mesh_chunk};

const MAX_REMESH_PER_FRAME: usize = 128;

#[derive(Resource, Default)]
pub struct RenderState {
    pub rebuild_all: bool,
    /// Frames the mini-viewport camera should stay active after a change.
    pub mini_dirty: u32,
}

#[derive(Resource)]
pub struct ChunkMeshes {
    pub chunks: HashMap<IVec3, (Entity, Handle<Mesh>)>,
    pub material: Handle<StandardMaterial>,
}

#[derive(Component)]
pub struct HoverCursor;

pub fn setup_render(
    mut commands: Commands,
    mut materials: ResMut<Assets<StandardMaterial>>,
    mut meshes: ResMut<Assets<Mesh>>,
) {
    let material = materials.add(StandardMaterial {
        base_color: Color::WHITE,
        unlit: true,
        perceptual_roughness: 1.0,
        ..default()
    });
    commands.insert_resource(ChunkMeshes {
        chunks: HashMap::new(),
        material,
    });

    // Ghost placement cursor. It lives on layer 2 so the mini-viewport (layer
    // 0) never bakes a stale cursor into its dirty-frame-only image.
    let cursor_material = materials.add(StandardMaterial {
        base_color: Color::srgba(0.2, 0.95, 1.0, 0.18),
        unlit: true,
        alpha_mode: AlphaMode::Blend,
        cull_mode: None,
        ..default()
    });
    commands.spawn((
        Mesh3d(meshes.add(Cuboid::new(1.0, 1.0, 1.0))),
        MeshMaterial3d(cursor_material),
        Transform::IDENTITY,
        Visibility::Hidden,
        RenderLayers::layer(2),
        HoverCursor,
    ));
}

pub fn update_hover_cursor_system(
    editor: Res<Editor>,
    gate: Res<crate::state::UiGate>,
    gizmo: Res<crate::gizmo::GizmoState>,
    mut cursors: Query<(&mut Transform, &mut Visibility), With<HoverCursor>>,
) {
    let active = !gate.pointer_over_ui && !gizmo.over_gizmo && !gizmo.dragging;
    let cell = active
        .then(|| editor.last_hit.map(|hit| crate::tools::cursor_cell(&editor, hit)))
        .flatten();
    for (mut transform, mut visibility) in &mut cursors {
        if let Some(cell) = cell {
            transform.translation = cell.as_vec3() + Vec3::splat(0.5);
            transform.scale = Vec3::splat(1.002);
            *visibility = Visibility::Visible;
        } else {
            *visibility = Visibility::Hidden;
        }
    }
}

#[derive(Resource, Default)]
pub struct RemeshQueue {
    order: VecDeque<IVec3>,
    queued: HashSet<IVec3>,
}

impl RemeshQueue {
    fn push(&mut self, coord: IVec3) {
        if self.queued.insert(coord) {
            self.order.push_back(coord);
        }
    }

    fn take(&mut self, max: usize) -> Vec<IVec3> {
        let mut out = Vec::with_capacity(max.min(self.order.len()));
        while out.len() < max {
            let Some(coord) = self.order.pop_front() else {
                break;
            };
            self.queued.remove(&coord);
            out.push(coord);
        }
        out
    }
}

pub fn remesh_system(
    mut commands: Commands,
    mut editor: ResMut<Editor>,
    mut state: ResMut<RenderState>,
    mut queue: ResMut<RemeshQueue>,
    mut chunk_meshes: ResMut<ChunkMeshes>,
    mut meshes: ResMut<Assets<Mesh>>,
) {
    if state.rebuild_all {
        state.rebuild_all = false;
        let mut coords: HashSet<IVec3> = chunk_meshes.chunks.keys().copied().collect();
        for layer in &editor.layers.layers {
            if !layer.visible {
                continue;
            }
            for coord in layer.grid.chunk_keys_sorted() {
                coords.insert(coord);
                for axis in [IVec3::X, IVec3::Y, IVec3::Z] {
                    coords.insert(coord - axis);
                    coords.insert(coord + axis);
                }
            }
        }
        let mut sorted: Vec<IVec3> = coords.into_iter().collect();
        sorted.sort_by_key(|coord| (coord.z, coord.y, coord.x));
        for coord in sorted {
            queue.push(coord);
        }
        state.mini_dirty = state.mini_dirty.max(4);
    }

    for coord in editor.layers.take_all_dirty() {
        queue.push(coord);
    }

    let batch = queue.take(MAX_REMESH_PER_FRAME);
    if batch.is_empty() {
        return;
    }
    state.mini_dirty = state.mini_dirty.max(3);

    let editor = &mut *editor;
    for coord in batch {
        let quads = mesh_chunk(|cell| editor.layers.slot_at(cell), coord);
        let visible = editor.layers.any_visible_chunk(coord);
        if quads.is_empty() && !visible {
            if let Some((entity, _)) = chunk_meshes.chunks.remove(&coord) {
                commands.entity(entity).despawn();
            }
            continue;
        }

        let arrays = build_arrays(&quads, editor.lighting, |slot| {
            editor
                .palette
                .material(slot)
                .map(|material| material.base_color())
                .unwrap_or([255, 0, 255])
        });
        let mut mesh = Mesh::new(
            PrimitiveTopology::TriangleList,
            RenderAssetUsages::default(),
        );
        mesh.insert_attribute(Mesh::ATTRIBUTE_POSITION, arrays.positions);
        mesh.insert_attribute(Mesh::ATTRIBUTE_NORMAL, arrays.normals);
        mesh.insert_attribute(Mesh::ATTRIBUTE_COLOR, arrays.colors);
        mesh.insert_indices(Indices::U32(arrays.indices));

        if let Some((_, handle)) = chunk_meshes.chunks.get(&coord) {
            if let Some(mut slot) = meshes.get_mut(handle) {
                *slot = mesh;
            }
        } else {
            let handle = meshes.add(mesh);
            let entity = commands
                .spawn((
                    Mesh3d(handle.clone()),
                    MeshMaterial3d(chunk_meshes.material.clone()),
                    Transform::IDENTITY,
                ))
                .id();
            chunk_meshes.chunks.insert(coord, (entity, handle));
        }
    }
}
