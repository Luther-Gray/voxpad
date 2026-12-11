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
use glam::IVec3;

const PAD: usize = 34;
type PadShape = ConstShape3u32<34, 34, 34>;

#[derive(Clone, Copy, PartialEq, Eq)]
struct SlotVoxel(u8);

impl BlockVoxel for SlotVoxel {
    fn get_visibility(&self) -> VoxelVisibility {
        if self.0 == 0 {
            VoxelVisibility::Empty
        } else {
            VoxelVisibility::Opaque
        }
    }
}

impl MergeVoxel for SlotVoxel {
    type MergeValue = u8;

    fn merge_value(&self) -> Self::MergeValue {
        self.0
    }
}

#[derive(Clone, Copy, Debug)]
pub struct FaceQuad {
    pub corners: [[f32; 3]; 4],
    pub normal: [f32; 3],
    pub slot: u8,
    /// Six indices into the four corners, wound for the face direction.
    pub indices: [u32; 6],
}

#[inline]
fn padded_index(x: i32, y: i32, z: i32) -> usize {
    x as usize + PAD * (y as usize + PAD * z as usize)
}

/// Mesh one chunk, reading slots through `read` (which may composite layers).
pub fn mesh_chunk<F>(read: F, coord: IVec3) -> Vec<FaceQuad>
where
    F: Fn(IVec3) -> u8,
{
    let origin = coord * CHUNK_I;
    let mut voxels = [SlotVoxel(0); PadShape::SIZE as usize];
    for z in 0..PAD as i32 {
        for y in 0..PAD as i32 {
            for x in 0..PAD as i32 {
                let world = origin + IVec3::new(x - 1, y - 1, z - 1);
                voxels[padded_index(x, y, z)] = SlotVoxel(read(world));
            }
        }
    }

    let mut buffer = GreedyQuadsBuffer::new(voxels.len());
    let faces = RIGHT_HANDED_Y_UP_CONFIG.faces;
    greedy_quads(
        &voxels,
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
            // The quad's minimum lies inside the interior, so this sample is
            // the merge value shared by the whole quad.
            let minimum = quad.minimum;
            let slot = voxels[padded_index(
                minimum[0] as i32,
                minimum[1] as i32,
                minimum[2] as i32,
            )]
            .0;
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
                indices: face.quad_mesh_indices(0),
            });
        }
    }
    quads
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

/// Turn quads into vertex arrays. `color_of` maps a palette slot to its
/// base sRGB color (ramp[2] in the editor).
pub fn build_arrays(
    quads: &[FaceQuad],
    shaded: bool,
    color_of: impl Fn(u8) -> [u8; 3],
) -> MeshArrays {
    let mut arrays = MeshArrays::default();
    arrays.positions.reserve(quads.len() * 4);
    arrays.normals.reserve(quads.len() * 4);
    arrays.colors.reserve(quads.len() * 4);
    arrays.indices.reserve(quads.len() * 6);

    for quad in quads {
        let base = arrays.positions.len() as u32;
        let shade = if shaded { face_shade(quad.normal) } else { 1.0 };
        let [r, g, b] = color_of(quad.slot);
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
        let arrays = build_arrays(&quads, true, |_| [128, 128, 128]);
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
        let lit = build_arrays(&quads, true, |_| [200, 100, 50]);
        let unlit = build_arrays(&quads, false, |_| [200, 100, 50]);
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
}
