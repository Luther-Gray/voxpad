//! Block meshing (ROADMAP C11): a padded 34³ gather around each 32³ chunk,
//! then `block_mesh::greedy_quads` with `ConstShape3u32<34,34,34>` and
//! `RIGHT_HANDED_Y_UP_CONFIG`. Only dirty chunks are remeshed by the app.
//!
//! This module produces renderer-neutral quads/arrays. It never imports Bevy.

use block_mesh::ndshape::{ConstShape, ConstShape3u32};
use block_mesh::{
    greedy_quads, GreedyQuadsBuffer, MergeVoxel, Voxel as BlockVoxel, VoxelVisibility,
    RIGHT_HANDED_Y_UP_CONFIG,
};
use crate::chunk::CHUNK_I;
use crate::light::{
    bucket_for, illumination_bucket, merge_key, split_merge_key, EmissiveIndex, Light, AMBIENT,
    FACE_DIRS,
};
use glam::IVec3;

const PAD: usize = 34;
type PadShape = ConstShape3u32<34, 34, 34>;

#[derive(Clone, Copy, PartialEq, Eq)]
struct KeyVoxel {
    slot: u8,
    key: u16,
}

impl BlockVoxel for KeyVoxel {
    fn get_visibility(&self) -> VoxelVisibility {
        if self.slot == 0 {
            VoxelVisibility::Empty
        } else {
            VoxelVisibility::Opaque
        }
    }
}

impl MergeVoxel for KeyVoxel {
    type MergeValue = u16;

    fn merge_value(&self) -> Self::MergeValue {
        self.key
    }
}

#[derive(Clone, Copy, Debug)]
pub struct FaceQuad {
    pub corners: [[f32; 3]; 4],
    pub normal: [f32; 3],
    pub slot: u8,
    /// Illumination bucket 0..=15. Always 0 on the lighting-off path.
    pub bucket: u8,
    /// Owning cell in world coordinates (the quad's minimum voxel).
    pub cell: IVec3,
    /// Six indices into the four corners, wound for the face direction.
    pub indices: [u32; 6],
}

#[inline]
fn padded_index(x: i32, y: i32, z: i32) -> usize {
    x as usize + PAD * (y as usize + PAD * z as usize)
}

fn greedy_to_quads(voxels: &[KeyVoxel], coord: IVec3, lit: bool) -> Vec<FaceQuad> {
    let origin = coord * CHUNK_I;
    let mut buffer = GreedyQuadsBuffer::new(voxels.len());
    let faces = RIGHT_HANDED_Y_UP_CONFIG.faces;
    greedy_quads(
        voxels,
        &PadShape {},
        [0; 3],
        [33; 3],
        &faces,
        &mut buffer,
    );

    let mut quads = Vec::new();
    for (group, face) in buffer.quads.groups.iter().zip(faces.iter()) {
        let normals = face.quad_mesh_normals();
        for quad in group {
            let minimum = quad.minimum;
            let key = voxels[padded_index(
                minimum[0] as i32,
                minimum[1] as i32,
                minimum[2] as i32,
            )]
            .key;
            let (slot, bucket) = if lit {
                split_merge_key(key)
            } else {
                (key as u8, 0)
            };
            if slot == 0 {
                continue;
            }
            let positions = face.quad_mesh_positions(quad, 1.0);
            let mut corners = [[0.0f32; 3]; 4];
            for (corner, position) in corners.iter_mut().zip(positions) {
                corner[0] = origin.x as f32 + position[0] - 1.0;
                corner[1] = origin.y as f32 + position[1] - 1.0;
                corner[2] = origin.z as f32 + position[2] - 1.0;
            }
            quads.push(FaceQuad {
                corners,
                normal: normals[0],
                slot,
                bucket,
                cell: origin
                    + IVec3::new(
                        minimum[0] as i32 - 1,
                        minimum[1] as i32 - 1,
                        minimum[2] as i32 - 1,
                    ),
                indices: face.quad_mesh_indices(0),
            });
        }
    }
    quads
}

/// Mesh one chunk with the slot-only merge path (lighting off). This is the
/// regression-pinned path: adding Phase 8 must not change its quad output.
pub fn mesh_chunk<F>(read: F, coord: IVec3) -> Vec<FaceQuad>
where
    F: Fn(IVec3) -> u8,
{
    let origin = coord * CHUNK_I;
    let mut voxels = [KeyVoxel { slot: 0, key: 0 }; PadShape::SIZE as usize];
    for z in 0..PAD as i32 {
        for y in 0..PAD as i32 {
            for x in 0..PAD as i32 {
                let world = origin + IVec3::new(x - 1, y - 1, z - 1);
                let slot = read(world);
                voxels[padded_index(x, y, z)] = KeyVoxel {
                    slot,
                    key: u16::from(slot),
                };
            }
        }
    }
    greedy_to_quads(&voxels, coord, false)
}

/// Mesh one chunk with per-voxel illumination buckets. `lights` should be the
/// enabled set (the app uses the slot-only path when this is empty).
pub fn mesh_chunk_lit<F, G>(
    read: F,
    glow: G,
    coord: IVec3,
    lights: &[Light],
    emissive: &EmissiveIndex,
    bounds: (IVec3, IVec3),
) -> Vec<FaceQuad>
where
    F: Fn(IVec3) -> u8,
    G: Fn(u8) -> f32,
{
    let origin = coord * CHUNK_I;
    let read_solid = |cell: IVec3| read(cell) != 0;
    let ambient_bucket = bucket_for(AMBIENT);
    let mut voxels = [KeyVoxel { slot: 0, key: 0 }; PadShape::SIZE as usize];
    for z in 0..PAD as i32 {
        for y in 0..PAD as i32 {
            for x in 0..PAD as i32 {
                let world = origin + IVec3::new(x - 1, y - 1, z - 1);
                let slot = read(world);
                let key = if slot == 0 {
                    0
                } else {
                    let exposed = FACE_DIRS.iter().any(|direction| {
                        let neighbour = world + *direction;
                        let outside =
                            neighbour.cmplt(bounds.0).any() || neighbour.cmpgt(bounds.1).any();
                        outside || !read_solid(neighbour)
                    });
                    let bucket = if exposed {
                        illumination_bucket(
                            world,
                            slot,
                            bounds,
                            &read_solid,
                            &glow,
                            lights,
                            emissive,
                        )
                    } else {
                        ambient_bucket
                    };
                    merge_key(slot, bucket)
                };
                voxels[padded_index(x, y, z)] = KeyVoxel { slot, key };
            }
        }
    }
    greedy_to_quads(&voxels, coord, true)
}

/// Flat per-face preview shading (C7). Never written to any file.
pub fn face_shade(normal: [f32; 3]) -> f32 {
    if normal[1] > 0.5 {
        1.0 // +Y
    } else if normal[1] < -0.5 {
        0.4 // -Y
    } else if normal[0] > 0.5 {
        0.8 // +X
    } else if normal[0] < -0.5 {
        0.7 // -X
    } else if normal[2] > 0.5 {
        0.85 // +Z
    } else {
        0.6 // -Z
    }
}

pub fn srgb_to_linear(channel: f32) -> f32 {
    if channel <= 0.04045 {
        channel / 12.92
    } else {
        ((channel + 0.055) / 1.055).powf(2.4)
    }
}

#[derive(Clone, Debug, Default)]
pub struct MeshArrays {
    pub positions: Vec<[f32; 3]>,
    pub normals: Vec<[f32; 3]>,
    pub colors: Vec<[f32; 4]>,
    pub indices: Vec<u32>,
}

/// Turn quads into vertex arrays. `color_of` maps `(slot, bucket)` to its
/// sRGB preview color; lighting-off callers ignore the bucket and use the
/// mid-ramp base colour.
pub fn build_arrays(
    quads: &[FaceQuad],
    shaded: bool,
    color_of: impl Fn(u8, u8) -> [u8; 3],
) -> MeshArrays {
    let mut arrays = MeshArrays::default();
    arrays.positions.reserve(quads.len() * 4);
    arrays.normals.reserve(quads.len() * 4);
    arrays.colors.reserve(quads.len() * 4);
    arrays.indices.reserve(quads.len() * 6);

    for quad in quads {
        let base = arrays.positions.len() as u32;
        let shade = if shaded { face_shade(quad.normal) } else { 1.0 };
        let [r, g, b] = color_of(quad.slot, quad.bucket);
        let color = [
            srgb_to_linear(r as f32 / 255.0 * shade),
            srgb_to_linear(g as f32 / 255.0 * shade),
            srgb_to_linear(b as f32 / 255.0 * shade),
            1.0,
        ];
        for corner in quad.corners {
            arrays.positions.push(corner);
            arrays.normals.push(quad.normal);
            arrays.colors.push(color);
        }
        for index in quad.indices {
            arrays.indices.push(base + index);
        }
    }
    arrays
}

/// Convenience for whole-grid meshing in tests and small exports.
pub fn mesh_grid(grid: &crate::grid::VoxelGrid, coord: IVec3) -> Vec<FaceQuad> {
    mesh_chunk(|cell| grid.get(cell), coord)
}

/// Number of quads a chunk would produce; useful for diagnostics.
pub fn chunk_quad_count<F: Fn(IVec3) -> u8>(read: F, coord: IVec3) -> usize {
    mesh_chunk(read, coord).len()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::grid::VoxelGrid;

    #[test]
    fn single_voxel_has_six_quads() {
        let mut grid = VoxelGrid::new([64, 64, 64]);
        grid.set(IVec3::new(5, 5, 5), 1);
        let quads = mesh_grid(&grid, IVec3::ZERO);
        assert_eq!(quads.len(), 6);
        let arrays = build_arrays(&quads, true, |_, _| [128, 128, 128]);
        assert_eq!(arrays.positions.len(), 24);
        assert_eq!(arrays.indices.len(), 36);
        assert_eq!(arrays.normals.len(), 24);
        assert_eq!(arrays.colors.len(), 24);
    }

    #[test]
    fn adjacent_voxels_hide_the_shared_face() {
        let mut grid = VoxelGrid::new([64, 64, 64]);
        grid.set(IVec3::new(5, 5, 5), 1);
        grid.set(IVec3::new(6, 5, 5), 1);
        let quads = mesh_grid(&grid, IVec3::ZERO);
        assert_eq!(quads.len(), 6);
        // The top face of both voxels greedily merges into one quad.
        let top = quads
            .iter()
            .find(|quad| quad.normal == [0.0, 1.0, 0.0])
            .unwrap();
        let xs: Vec<f32> = top.corners.iter().map(|corner| corner[0]).collect();
        let min_x = xs.iter().cloned().fold(f32::INFINITY, f32::min);
        let max_x = xs.iter().cloned().fold(f32::NEG_INFINITY, f32::max);
        assert_eq!(max_x - min_x, 2.0);
    }

    #[test]
    fn seam_faces_are_hidden_by_neighbour_chunk() {
        let mut grid = VoxelGrid::new([64, 64, 64]);
        grid.set(IVec3::new(31, 5, 5), 1);
        grid.set(IVec3::new(32, 5, 5), 1);
        let left = mesh_grid(&grid, IVec3::ZERO);
        let right = mesh_grid(&grid, IVec3::X);
        assert_eq!(left.len() + right.len(), 10);
    }

    #[test]
    fn face_shades_are_the_pinned_factors() {
        assert_eq!(face_shade([0.0, 1.0, 0.0]), 1.0);
        assert_eq!(face_shade([0.0, -1.0, 0.0]), 0.4);
        assert_eq!(face_shade([1.0, 0.0, 0.0]), 0.8);
        assert_eq!(face_shade([-1.0, 0.0, 0.0]), 0.7);
        assert_eq!(face_shade([0.0, 0.0, 1.0]), 0.85);
        assert_eq!(face_shade([0.0, 0.0, -1.0]), 0.6);
    }

    #[test]
    fn lighting_toggle_changes_colors_only() {
        let mut grid = VoxelGrid::new([64, 64, 64]);
        grid.set(IVec3::new(1, 2, 3), 2);
        let quads = mesh_grid(&grid, IVec3::ZERO);
        let lit = build_arrays(&quads, true, |_, _| [200, 100, 50]);
        let unlit = build_arrays(&quads, false, |_, _| [200, 100, 50]);
        assert_eq!(lit.positions, unlit.positions);
        assert_eq!(lit.indices, unlit.indices);
        assert_ne!(lit.colors, unlit.colors);
    }

    #[test]
    fn empty_chunk_meshes_to_nothing() {
        let grid = VoxelGrid::new([64, 64, 64]);
        assert!(mesh_grid(&grid, IVec3::ZERO).is_empty());
    }

    #[test]
    fn chunk_volume_constant_is_32_cubed() {
        assert_eq!(crate::chunk::CHUNK_VOL, 32 * 32 * 32);
    }

    #[allow(clippy::type_complexity)]
    fn geometry(quads: &[FaceQuad]) -> Vec<([[f32; 3]; 4], [f32; 3], [u32; 6])> {
        quads
            .iter()
            .map(|quad| (quad.corners, quad.normal, quad.indices))
            .collect()
    }

    #[test]
    fn lit_path_with_no_lights_keeps_the_same_geometry() {
        let mut grid = VoxelGrid::new([64, 64, 64]);
        grid.set(IVec3::new(4, 0, 4), 1);
        grid.set(IVec3::new(5, 0, 4), 1);
        let plain = mesh_grid(&grid, IVec3::ZERO);
        let lit = mesh_chunk_lit(
            |cell| grid.get(cell),
            |_| 0.0,
            IVec3::ZERO,
            &[],
            &EmissiveIndex::empty(),
            (IVec3::ZERO, IVec3::splat(63)),
        );
        assert_eq!(geometry(&plain), geometry(&lit));
        assert!(lit.iter().all(|quad| quad.bucket == bucket_for(AMBIENT)));
    }

    #[test]
    fn shadow_boundary_splits_a_greedy_quad() {
        let mut grid = VoxelGrid::new([32, 32, 32]);
        grid.set(IVec3::new(4, 0, 4), 1);
        grid.set(IVec3::new(5, 0, 4), 1);
        // Occlude the left cell's top face only.
        grid.set(IVec3::new(4, 3, 4), 1);
        let light = Light {
            id: 0,
            position: [4.5, 10.0, 4.5],
            tint: [255, 255, 255],
            intensity: 1.0,
            radius: 40.0,
            enabled: true,
        };
        let quads = mesh_chunk_lit(
            |cell| grid.get(cell),
            |_| 0.0,
            IVec3::ZERO,
            &[light],
            &EmissiveIndex::empty(),
            (IVec3::ZERO, IVec3::splat(31)),
        );
        let top = quads
            .iter()
            .filter(|quad| {
                quad.normal == [0.0, 1.0, 0.0]
                    && quad.corners.iter().all(|corner| corner[1] < 1.5)
            })
            .count();
        assert_eq!(top, 2, "shadow boundary must split the merged top face");
        let buckets: Vec<u8> = quads
            .iter()
            .filter(|quad| {
                quad.normal == [0.0, 1.0, 0.0]
                    && quad.corners.iter().all(|corner| corner[1] < 1.5)
            })
            .map(|quad| quad.bucket)
            .collect();
        assert_ne!(buckets[0], buckets[1]);
    }
}
