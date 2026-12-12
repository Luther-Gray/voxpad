//! Chunk mesh rendering: deterministic dirty queue, per-frame cap 128, one
//! Bevy mesh entity per chunk, vertex-colored unlit material.

use crate::state::Editor;
use bevy::asset::RenderAssetUsages;
use bevy::camera::visibility::RenderLayers;
use bevy::mesh::{Indices, PrimitiveTopology};
use bevy::prelude::*;
use bevy::tasks::{ComputeTaskPool, ParallelSlice};
use glam::IVec3;
use std::collections::{HashMap, HashSet, VecDeque};
use voxpad_core::light::{
    light_affects_chunk, ramp_t, EmissiveIndex, Light, EMISSIVE_CELL_BUDGET,
};
use voxpad_core::mesh::{build_arrays, mesh_chunk, mesh_chunk_lit, FaceQuad};

const MAX_REMESH_PER_FRAME: usize = 128;
/// Minimum spacing between relights while a light is being dragged
/// (owner-vetoed Phase 8 constant).
const RELIGHT_INTERVAL: f32 = 0.25;

#[derive(Resource, Default)]
pub struct RenderState {
    pub rebuild_all: bool,
    /// Set by the throttle when a pending light change may be applied.
    pub relight_ready: bool,
    /// Frames the mini-viewport camera should stay active after a change.
    pub mini_dirty: u32,
    pub relight_pending: bool,
    pub relight_dragging: bool,
    pub relight_cooldown: f32,
}

/// Cached inputs shared by consecutive remesh batches.
#[derive(Resource, Default)]
pub struct RelightCache {
    /// Light set the visible meshes were last built with (effective lights only).
    applied: Option<AppliedLights>,
    emissive: Option<EmissiveIndex>,
    emissive_stale: bool,
    /// The lit/flat render mode currently applied to the meshes.
    lit: bool,
}

#[derive(Clone)]
struct AppliedLights {
    lighting: bool,
    lights: Vec<Light>,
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
    let active =
        !gate.pointer_over_ui && !gizmo.over_gizmo && !gizmo.dragging && !editor.dragging_any_light();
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

pub fn relight_throttle_system(time: Res<Time>, mut render: ResMut<RenderState>) {
    let dt = time.delta_secs();
    render.relight_cooldown = (render.relight_cooldown - dt).max(0.0);
    if !render.relight_pending {
        return;
    }
    if render.relight_dragging && render.relight_cooldown > 0.0 {
        return;
    }
    render.relight_pending = false;
    render.relight_cooldown = RELIGHT_INTERVAL;
    // Remesh drains this and queues only the chunks the changed lights can
    // touch; a full rebuild is reserved for changes that cannot be bounded.
    render.relight_ready = true;
}

fn effective_lights(editor: &Editor) -> Vec<Light> {
    editor
        .lights
        .iter()
        .filter(|light| light.effective())
        .cloned()
        .collect()
}

/// Every chunk a rebuild may need, plus the one-chunk seam margin used by
/// voxel edits. Full relights reuse this (the extra empty chunks are cheap).
fn all_chunk_coords(editor: &Editor, chunk_meshes: &ChunkMeshes) -> Vec<IVec3> {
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
    sorted
}

/// Chunks whose illumination can differ between the applied light set and
/// `lights`. `None` means the change cannot be bounded and everything needs a
/// rebuild; `Some([])` means nothing visible changed.
fn relight_chunks(
    applied: Option<&AppliedLights>,
    lighting: bool,
    lights: &[Light],
    chunk_meshes: &ChunkMeshes,
) -> Option<Vec<IVec3>> {
    if !lighting {
        // The slot-only path ignores lights entirely.
        return Some(Vec::new());
    }
    let applied = applied?;
    if applied.lighting != lighting {
        return None;
    }

    let before: HashMap<u8, &Light> = applied.lights.iter().map(|light| (light.id, light)).collect();
    let after: HashMap<u8, &Light> = lights.iter().map(|light| (light.id, light)).collect();
    let mut ids: Vec<u8> = before.keys().chain(after.keys()).copied().collect();
    ids.sort_unstable();
    ids.dedup();

    let mut affected: HashSet<IVec3> = HashSet::new();
    for id in ids {
        let old = before.get(&id).copied();
        let new = after.get(&id).copied();
        if old == new {
            continue;
        }
        // Both ends matter: cells that were lit by the old placement must be
        // rebuilt even if the new placement no longer reaches them.
        for light in [old, new].into_iter().flatten() {
            for &coord in chunk_meshes.chunks.keys() {
                if light_affects_chunk(light.position, light.radius, coord) {
                    affected.insert(coord);
                }
            }
        }
    }

    let mut out: Vec<IVec3> = affected.into_iter().collect();
    out.sort_by_key(|coord| (coord.z, coord.y, coord.x));
    Some(out)
}

fn mesh_one(
    editor: &Editor,
    coord: IVec3,
    lit: bool,
    lights: &[Light],
    emissive: &EmissiveIndex,
    bounds: (IVec3, IVec3),
) -> Vec<FaceQuad> {
    if lit {
        mesh_chunk_lit(
            |cell| editor.layers.slot_at(cell),
            |slot| editor.palette.material(slot).map_or(0.0, |m| m.glow),
            coord,
            lights,
            emissive,
            bounds,
        )
    } else {
        mesh_chunk(|cell| editor.layers.slot_at(cell), coord)
    }
}

#[allow(clippy::too_many_arguments)]
pub fn remesh_system(
    mut commands: Commands,
    mut editor: ResMut<Editor>,
    mut state: ResMut<RenderState>,
    mut queue: ResMut<RemeshQueue>,
    mut chunk_meshes: ResMut<ChunkMeshes>,
    mut meshes: ResMut<Assets<Mesh>>,
    mut mini: ResMut<crate::miniview::MiniView>,
    mut cache: ResMut<RelightCache>,
) {
    let dirty = editor.layers.take_all_dirty();
    let mut geometry_changed = !dirty.is_empty();
    if geometry_changed {
        // Emissive spill indexes the composite, so any voxel change can move it.
        cache.emissive_stale = true;
    }

    let lights = effective_lights(&editor);
    let rebuild = std::mem::take(&mut state.rebuild_all);
    let relight_ready = std::mem::take(&mut state.relight_ready);
    if rebuild {
        cache.emissive_stale = true;
    }

    // Rebuilding the emissive index means recompositing every layer, so keep it
    // across pure light moves; voxel/document changes mark it stale.
    let has_glow = editor
        .palette
        .materials()
        .iter()
        .any(|material| material.glow > 0.0);
    let cached = cache.emissive.take();
    let cached_had_sources = cached
        .as_ref()
        .is_some_and(|index| !index.is_empty());
    let need_emissive = cache.emissive_stale || cached.is_none();
    let mut emissive = cached.unwrap_or_default();
    if editor.lighting && has_glow {
        if need_emissive {
            let composite = editor.layers.composite();
            emissive = EmissiveIndex::build(
                composite.occupied_sorted(),
                |slot| editor.palette.material(slot).map_or(0.0, |m| m.glow),
                EMISSIVE_CELL_BUDGET,
            );
            editor.light_notice = emissive.truncated.then(|| {
                format!(
                    "Emissive spill truncated at {EMISSIVE_CELL_BUDGET} source cells; nearest-region subset used."
                )
            });
            cache.emissive_stale = false;
        }
    } else {
        emissive = EmissiveIndex::empty();
        editor.light_notice = None;
    }
    let lit = editor.lighting && (!lights.is_empty() || !emissive.is_empty());

    // Flat swatches and lit shading are different meshes for every chunk, and
    // the first/last light or the first glow voxel flips between them.
    let mode_changed = cache.lit != lit;
    if mode_changed {
        cache.lit = lit;
    }

    if rebuild || mode_changed {
        if rebuild {
            geometry_changed = true;
        }
        cache.applied = Some(AppliedLights {
            lighting: editor.lighting,
            lights: lights.clone(),
        });
        for coord in all_chunk_coords(&editor, &chunk_meshes) {
            queue.push(coord);
        }
        state.mini_dirty = state.mini_dirty.max(4);
    } else if relight_ready {
        let snapshot = AppliedLights {
            lighting: editor.lighting,
            lights: lights.clone(),
        };
        match relight_chunks(cache.applied.as_ref(), editor.lighting, &lights, &chunk_meshes) {
            Some(chunks) => {
                if !chunks.is_empty() {
                    for coord in chunks {
                        queue.push(coord);
                    }
                    state.mini_dirty = state.mini_dirty.max(4);
                }
                cache.applied = Some(snapshot);
            }
            None => {
                // Unbounded change (first relight, lighting flip): rebuild it all.
                for coord in all_chunk_coords(&editor, &chunk_meshes) {
                    queue.push(coord);
                }
                state.mini_dirty = state.mini_dirty.max(4);
                cache.applied = Some(snapshot);
            }
        }
    }

    // Emissive spill reaches 6 voxels past a source, so a glow edit can change
    // a neighbouring chunk without touching its boundary cells. One chunk of
    // margin covers the radius; the queue dedups the overlap.
    let spread_emissive =
        has_glow && (!emissive.is_empty() || cached_had_sources);
    for coord in dirty {
        queue.push(coord);
        if spread_emissive {
            for dz in -1..=1 {
                for dy in -1..=1 {
                    for dx in -1..=1 {
                        queue.push(coord + IVec3::new(dx, dy, dz));
                    }
                }
            }
        }
    }

    let batch = queue.take(MAX_REMESH_PER_FRAME);
    if batch.is_empty() {
        cache.emissive = if editor.lighting && has_glow {
            Some(emissive)
        } else {
            None
        };
        return;
    }
    state.mini_dirty = state.mini_dirty.max(3);
    if geometry_changed {
        // Pure light moves reuse the hero framing; the mini still re-renders.
        mini.reframe = true;
    }

    let dims = editor.layers.dims();
    let bounds = (
        IVec3::ZERO,
        IVec3::new(dims[0] as i32 - 1, dims[1] as i32 - 1, dims[2] as i32 - 1),
    );

    let editor_ref: &Editor = &editor;
    let planned: Vec<(IVec3, Vec<FaceQuad>)> = if let Some(pool) = ComputeTaskPool::try_get() {
        batch
            .par_splat_map(pool, None, |_, coords| {
                coords
                    .iter()
                    .map(|&coord| {
                        (
                            coord,
                            mesh_one(editor_ref, coord, lit, &lights, &emissive, bounds),
                        )
                    })
                    .collect::<Vec<_>>()
            })
            .into_iter()
            .flatten()
            .collect()
    } else {
        // Task pools are initialized by DefaultPlugins; tests may run without one.
        batch
            .iter()
            .map(|&coord| {
                (
                    coord,
                    mesh_one(editor_ref, coord, lit, &lights, &emissive, bounds),
                )
            })
            .collect()
    };

    for (coord, quads) in planned {
        let visible = editor.layers.any_visible_chunk(coord);
        if quads.is_empty() && !visible {
            if let Some((entity, _)) = chunk_meshes.chunks.remove(&coord) {
                commands.entity(entity).despawn();
            }
            continue;
        }

        let arrays = build_arrays(&quads, editor.lighting, |slot, bucket| {
            editor
                .palette
                .material(slot)
                .map(|material| {
                    if lit {
                        material.sample_ramp(ramp_t(bucket))
                    } else {
                        material.base_color()
                    }
                })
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

    cache.emissive = if editor.lighting && has_glow {
        Some(emissive)
    } else {
        None
    };
}

#[cfg(test)]
mod tests {
    use super::*;

    fn meshes_at(coords: &[IVec3]) -> ChunkMeshes {
        let mut chunks = HashMap::new();
        for &coord in coords {
            chunks.insert(coord, (Entity::PLACEHOLDER, Handle::default()));
        }
        ChunkMeshes {
            chunks,
            material: Handle::default(),
        }
    }

    fn light(position: [f32; 3], radius: f32) -> Light {
        Light {
            id: 0,
            position,
            tint: [255, 255, 255],
            intensity: 1.0,
            radius,
            enabled: true,
        }
    }

    #[test]
    fn relight_only_touches_chunks_near_old_and_new_positions() {
        let meshes = meshes_at(&[
            IVec3::new(0, 0, 0),
            IVec3::new(6, 0, 0),
            IVec3::new(12, 0, 0),
        ]);
        let applied = AppliedLights {
            lighting: true,
            lights: vec![light([8.0, 8.0, 8.0], 8.0)],
        };
        let moved = vec![light([200.0, 16.0, 16.0], 8.0)];
        let chunks = relight_chunks(Some(&applied), true, &moved, &meshes).unwrap();
        // The origin chunk sat under the old light, chunk 6 under the new one,
        // and chunk 12 is outside both falloff spheres.
        assert_eq!(chunks, vec![IVec3::new(0, 0, 0), IVec3::new(6, 0, 0)]);
    }

    #[test]
    fn relight_queues_the_sphere_for_tint_only_changes() {
        let meshes = meshes_at(&[IVec3::ZERO]);
        let applied = AppliedLights {
            lighting: true,
            lights: vec![light([8.0, 8.0, 8.0], 8.0)],
        };
        let mut tinted = applied.lights.clone();
        tinted[0].tint = [10, 20, 30];
        assert_eq!(
            relight_chunks(Some(&applied), true, &tinted, &meshes),
            Some(vec![IVec3::ZERO]),
        );
    }

    #[test]
    fn relight_falls_back_when_the_light_set_cannot_be_diffed() {
        let meshes = meshes_at(&[IVec3::ZERO]);
        let off = AppliedLights {
            lighting: false,
            lights: Vec::new(),
        };
        // Unknown baseline, or lighting switched on: full rebuild.
        assert!(relight_chunks(None, true, &[], &meshes).is_none());
        assert!(relight_chunks(Some(&off), true, &[], &meshes).is_none());
        // Lighting off ignores lights entirely.
        assert_eq!(relight_chunks(Some(&off), false, &[], &meshes), Some(Vec::new()));
    }
}
