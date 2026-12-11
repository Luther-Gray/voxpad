//! Amanatides–Woo DDA voxel picking (ROADMAP §2.5).
//!
//! Parameterised by a cell reader closure so it works over the live grid, a
//! composite of layers, or the *pre-stroke* state. The stroke path uses the
//! last case so voxels placed earlier in the same drag cannot occlude the ray
//! (which would make brushes runaway-stack).

use crate::grid::VoxelGrid;
use glam::{IVec3, Vec3};

pub const MAX_DDA_STEPS: u64 = 65_536;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Hit {
    pub cell: IVec3,
    /// Entry-face normal. Addition targets `cell + normal`. `IVec3::ZERO` when
    /// the ray starts inside a solid cell.
    pub normal: IVec3,
    pub hit_voxel: bool,
}

fn step_budget(start: IVec3, bounds: (IVec3, IVec3)) -> u64 {
    let far = |s: i32, lo: i32, hi: i32| s.abs_diff(lo).max(s.abs_diff(hi)) as u64;
    let l1 = far(start.x, bounds.0.x, bounds.1.x)
        + far(start.y, bounds.0.y, bounds.1.y)
        + far(start.z, bounds.0.z, bounds.1.z);
    (l1 + 1).min(MAX_DDA_STEPS)
}

#[inline]
fn next_boundary(cell: i32, step: i32) -> f32 {
    if step > 0 {
        (cell + 1) as f32
    } else {
        cell as f32
    }
}

/// DDA through the inclusive world-space `bounds`. `read` returns whether the
/// cell is solid. On a miss with a downward ray, falls back to the y = 0 floor
/// plane (returns the cell below the plane: y = -1).
pub fn pick_with<F>(
    read: F,
    bounds: (IVec3, IVec3),
    origin: Vec3,
    dir: Vec3,
) -> Option<Hit>
where
    F: Fn(IVec3) -> bool,
{
    let dir = if dir.length_squared() > 0.0 {
        dir.normalize()
    } else {
        return None;
    };
    let step = IVec3::new(
        if dir.x > 0.0 { 1 } else if dir.x < 0.0 { -1 } else { 0 },
        if dir.y > 0.0 { 1 } else if dir.y < 0.0 { -1 } else { 0 },
        if dir.z > 0.0 { 1 } else if dir.z < 0.0 { -1 } else { 0 },
    );

    let mut cell = IVec3::new(
        origin.x.floor() as i32,
        origin.y.floor() as i32,
        origin.z.floor() as i32,
    );

    let inf = f32::INFINITY;
    let mut t_max = Vec3::new(
        if dir.x != 0.0 {
            (next_boundary(cell.x, step.x) - origin.x) / dir.x
        } else {
            inf
        },
        if dir.y != 0.0 {
            (next_boundary(cell.y, step.y) - origin.y) / dir.y
        } else {
            inf
        },
        if dir.z != 0.0 {
            (next_boundary(cell.z, step.z) - origin.z) / dir.z
        } else {
            inf
        },
    );
    let t_delta = Vec3::new(
        if dir.x != 0.0 { (1.0 / dir.x).abs() } else { inf },
        if dir.y != 0.0 { (1.0 / dir.y).abs() } else { inf },
        if dir.z != 0.0 { (1.0 / dir.z).abs() } else { inf },
    );

    let mut normal = IVec3::ZERO;

    for _ in 0..step_budget(cell, bounds) {
        if read(cell) {
            return Some(Hit {
                cell,
                normal,
                hit_voxel: true,
            });
        }

        if t_max.x < t_max.y && t_max.x < t_max.z {
            cell.x += step.x;
            t_max.x += t_delta.x;
            normal = IVec3::new(-step.x, 0, 0);
        } else if t_max.y < t_max.z {
            cell.y += step.y;
            t_max.y += t_delta.y;
            normal = IVec3::new(0, -step.y, 0);
        } else {
            cell.z += step.z;
            t_max.z += t_delta.z;
            normal = IVec3::new(0, 0, -step.z);
        }

        // Below the floor and still going down: nothing can be hit.
        if cell.y < bounds.0.y && step.y <= 0 {
            break;
        }
    }

    // Floor fallback for first placement on an empty scene.
    if dir.y < 0.0 {
        let t = -origin.y / dir.y;
        if t > 0.0 {
            let point = origin + dir * t;
            let floor = IVec3::new(point.x.floor() as i32, 0, point.z.floor() as i32);
            return Some(Hit {
                cell: floor + IVec3::NEG_Y,
                normal: IVec3::Y,
                hit_voxel: false,
            });
        }
    }
    None
}

pub fn pick(grid: &VoxelGrid, origin: Vec3, dir: Vec3) -> Option<Hit> {
    let dims = grid.dims();
    let bounds = (
        IVec3::ZERO,
        IVec3::new(dims[0] as i32 - 1, dims[1] as i32 - 1, dims[2] as i32 - 1),
    );
    pick_with(|cell| grid.get(cell) != 0, bounds, origin, dir)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn grid64() -> VoxelGrid {
        VoxelGrid::new([64, 64, 64])
    }

    #[test]
    fn hits_single_voxel_from_negative_x() {
        let mut grid = grid64();
        grid.set(IVec3::new(5, 0, 0), 1);
        let hit = pick(&grid, Vec3::new(-1.0, 0.5, 0.5), Vec3::X).unwrap();
        assert_eq!(hit.cell, IVec3::new(5, 0, 0));
        assert_eq!(hit.normal, IVec3::new(-1, 0, 0));
        assert!(hit.hit_voxel);
    }

    #[test]
    fn hits_single_voxel_from_above() {
        let mut grid = grid64();
        grid.set(IVec3::new(2, 3, 2), 1);
        let hit = pick(&grid, Vec3::new(2.5, 10.0, 2.5), Vec3::NEG_Y).unwrap();
        assert_eq!(hit.cell, IVec3::new(2, 3, 2));
        assert_eq!(hit.normal, IVec3::Y);
    }

    #[test]
    fn empty_ray_falls_to_floor() {
        let grid = grid64();
        let hit = pick(&grid, Vec3::new(5.5, 10.0, 5.5), Vec3::NEG_Y).unwrap();
        assert!(!hit.hit_voxel);
        assert_eq!(hit.normal, IVec3::Y);
        assert_eq!(hit.cell, IVec3::new(5, -1, 5));
    }

    #[test]
    fn horizontal_miss_has_no_floor_fallback() {
        let grid = grid64();
        assert!(pick(&grid, Vec3::new(5.5, 5.5, 5.5), Vec3::X).is_none());
    }

    #[test]
    fn pre_stroke_reader_skips_same_stroke_cells() {
        let mut grid = grid64();
        grid.set(IVec3::new(5, 0, 0), 1);
        grid.set(IVec3::new(10, 0, 0), 1);
        let dims = grid.dims();
        let bounds = (IVec3::ZERO, IVec3::new(dims[0] as i32, dims[1] as i32, dims[2] as i32));
        // Pretend the cell at x=5 was painted earlier in this stroke and was
        // empty before the stroke. The ray must pass through it.
        let origin = Vec3::new(-1.0, 0.5, 0.5);
        let hit = pick_with(
            |cell| {
                if cell == IVec3::new(5, 0, 0) {
                    false
                } else {
                    grid.get(cell) != 0
                }
            },
            bounds,
            origin,
            Vec3::X,
        )
        .unwrap();
        assert_eq!(hit.cell, IVec3::new(10, 0, 0));
    }

    #[test]
    fn diagonal_ray_hits_expected_cell() {
        let mut grid = grid64();
        grid.set(IVec3::new(4, 4, 4), 1);
        let hit = pick(&grid, Vec3::new(0.5, 0.5, 0.5), Vec3::ONE).unwrap();
        assert_eq!(hit.cell, IVec3::new(4, 4, 4));
    }

    #[test]
    fn ray_starting_inside_solid_reports_zero_normal() {
        let mut grid = grid64();
        grid.set(IVec3::new(3, 3, 3), 1);
        let hit = pick(&grid, Vec3::new(3.5, 3.5, 3.5), Vec3::X).unwrap();
        assert_eq!(hit.cell, IVec3::new(3, 3, 3));
        assert_eq!(hit.normal, IVec3::ZERO);
    }
}
