//! Integer rasterisers for the brush/line/shape tools, plus flood fill and
//! deterministic change planning. No floats in the emitted cell math.

use crate::grid::VoxelGrid;
use glam::IVec3;
use std::collections::{BTreeMap, HashSet, VecDeque};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ShapeKind {
    Cube,
    Sphere,
    Rect,
    Ellipse,
}

impl ShapeKind {
    pub const ALL: [ShapeKind; 4] = [
        ShapeKind::Cube,
        ShapeKind::Sphere,
        ShapeKind::Rect,
        ShapeKind::Ellipse,
    ];

    pub fn label(self) -> &'static str {
        match self {
            ShapeKind::Cube => "Cube",
            ShapeKind::Sphere => "Sphere",
            ShapeKind::Rect => "Rect",
            ShapeKind::Ellipse => "Ellipse",
        }
    }

    /// Cube/Sphere are true 3D shapes; Rect/Ellipse are one-voxel planes.
    pub fn is_planar(self) -> bool {
        matches!(self, ShapeKind::Rect | ShapeKind::Ellipse)
    }
}

#[inline]
fn axis_minmax(a: IVec3, b: IVec3) -> (IVec3, IVec3) {
    (a.min(b), a.max(b))
}

/// 3D Bresenham line, inclusive of both endpoints, deduplicated.
pub fn line(a: IVec3, b: IVec3) -> Vec<IVec3> {
    let delta = b - a;
    let steps = delta.x.abs().max(delta.y.abs()).max(delta.z.abs());
    if steps == 0 {
        return vec![a];
    }
    let mut out = Vec::with_capacity(steps as usize + 1);
    let steps_i = steps as i64;
    for i in 0..=steps_i {
        let cell = IVec3::new(
            a.x + round_div(i64::from(delta.x) * i, steps_i),
            a.y + round_div(i64::from(delta.y) * i, steps_i),
            a.z + round_div(i64::from(delta.z) * i, steps_i),
        );
        if out.last() != Some(&cell) {
            out.push(cell);
        }
    }
    out
}

#[inline]
fn round_div(numerator: i64, denominator: i64) -> i32 {
    debug_assert!(denominator > 0);
    let half = denominator / 2;
    let adjusted = if numerator >= 0 {
        numerator + half
    } else {
        numerator - half
    };
    (adjusted / denominator) as i32
}

/// Filled inclusive box between two corners.
pub fn box_cells(a: IVec3, b: IVec3) -> Vec<IVec3> {
    let (min, max) = axis_minmax(a, b);
    let mut out = Vec::with_capacity(
        ((max.x - min.x + 1) * (max.y - min.y + 1) * (max.z - min.z + 1)) as usize,
    );
    for z in min.z..=max.z {
        for y in min.y..=max.y {
            for x in min.x..=max.x {
                out.push(IVec3::new(x, y, z));
            }
        }
    }
    out
}

/// One-voxel-thick rectangle on the plane perpendicular to `axis`.
pub fn rect_cells(a: IVec3, b: IVec3, axis: usize) -> Vec<IVec3> {
    let (min, max) = axis_minmax(a, b);
    let plane = a[axis];
    let mut out = Vec::new();
    for z in min.z..=max.z {
        for y in min.y..=max.y {
            for x in min.x..=max.x {
                let mut cell = IVec3::new(x, y, z);
                cell[axis] = plane;
                out.push(cell);
            }
        }
    }
    out.sort_by_key(|c| (c.z, c.y, c.x));
    out
}

/// Filled ellipsoid inscribed in the inclusive box between two corners.
pub fn ellipsoid_cells(a: IVec3, b: IVec3) -> Vec<IVec3> {
    let (min, max) = axis_minmax(a, b);
    let span = max - min; // 0..=511
    let center2 = min + max; // doubled centre
    let mut out = Vec::new();
    for z in min.z..=max.z {
        for y in min.y..=max.y {
            for x in min.x..=max.x {
                let p = IVec3::new(x, y, z);
                let d = p * 2 - center2;
                if inside_ellipsoid(d, span) {
                    out.push(p);
                }
            }
        }
    }
    out
}

fn inside_ellipsoid(d: IVec3, span: IVec3) -> bool {
    // Degenerate axes collapse the shape by one dimension. The general
    // quadratic form would make the zero-span product `0 <= 0` true at every
    // corner, so handle the active-axis cases explicitly.
    let axes: Vec<(i64, i64)> = (0..3)
        .filter_map(|axis| {
            let s = i64::from(span[axis]);
            if s == 0 {
                if d[axis] != 0 {
                    return Some((0, -1)); // marker: point off the plane
                }
                None
            } else {
                Some((i64::from(d[axis]), s))
            }
        })
        .collect();
    if axes.iter().any(|&(_, s)| s < 0) {
        return false;
    }
    match axes.len() {
        0 => true, // one cell
        1 => {
            let (dv, sv) = axes[0];
            dv * dv <= sv * sv
        }
        2 => {
            let (d0, s0) = axes[0];
            let (d1, s1) = axes[1];
            d0 * d0 * s1 * s1 + d1 * d1 * s0 * s0 <= s0 * s0 * s1 * s1
        }
        _ => {
            let (d0, s0) = axes[0];
            let (d1, s1) = axes[1];
            let (d2, s2) = axes[2];
            let s0_2 = s0 * s0;
            let s1_2 = s1 * s1;
            let s2_2 = s2 * s2;
            d0 * d0 * s1_2 * s2_2
                + d1 * d1 * s0_2 * s2_2
                + d2 * d2 * s0_2 * s1_2
                <= s0_2 * s1_2 * s2_2
        }
    }
}

/// Filled one-voxel-thick ellipse on the plane axis.
pub fn ellipse_cells(a: IVec3, b: IVec3, axis: usize) -> Vec<IVec3> {
    let (min, max) = axis_minmax(a, b);
    let plane = a[axis];
    let span = max - min;
    let center2 = min + max;
    let mut out = Vec::new();
    for z in min.z..=max.z {
        for y in min.y..=max.y {
            for x in min.x..=max.x {
                let mut cell = IVec3::new(x, y, z);
                cell[axis] = plane;
                let d = cell * 2 - center2;
                if inside_ellipsoid(d, span) {
                    out.push(cell);
                }
            }
        }
    }
    out
}

/// Rasterise a shape. `axis` is the face axis for planar shapes (0=x,1=y,2=z).
pub fn shape_cells(kind: ShapeKind, a: IVec3, b: IVec3, axis: usize) -> Vec<IVec3> {
    match kind {
        ShapeKind::Cube => box_cells(a, b),
        ShapeKind::Sphere => ellipsoid_cells(a, b),
        ShapeKind::Rect => rect_cells(a, b, axis),
        ShapeKind::Ellipse => ellipse_cells(a, b, axis),
    }
}

/// Shift-drag aspect lock: force every delta component to the same magnitude
/// (the largest one), preserving each sign.
pub fn lock_aspect(anchor: IVec3, corner: IVec3) -> IVec3 {
    let delta = corner - anchor;
    let extent = delta.x.abs().max(delta.y.abs()).max(delta.z.abs());
    let sign = |v: i32| if v < 0 { -1 } else { 1 };
    anchor + IVec3::new(sign(delta.x) * extent, sign(delta.y) * extent, sign(delta.z) * extent)
}

/// Connected same-slot region (6-neighbour) containing `start`. Returns an
/// empty vector when `start` is out of bounds or air.
pub fn flood_region(grid: &VoxelGrid, start: IVec3) -> Vec<IVec3> {
    let target = grid.get(start);
    if target == 0 || !grid.in_bounds(start) {
        return Vec::new();
    }
    let mut seen = HashSet::new();
    let mut queue = VecDeque::new();
    seen.insert(start);
    queue.push_back(start);
    let mut out = Vec::new();
    while let Some(cell) = queue.pop_front() {
        out.push(cell);
        for axis in [IVec3::X, IVec3::NEG_X, IVec3::Y, IVec3::NEG_Y, IVec3::Z, IVec3::NEG_Z] {
            let next = cell + axis;
            if grid.in_bounds(next) && !seen.contains(&next) && grid.get(next) == target {
                seen.insert(next);
                queue.push_back(next);
            }
        }
    }
    out.sort_by_key(|c| (c.z, c.y, c.x));
    out
}

/// Paint-flood changes: every cell in the connected same-slot region becomes
/// `new_slot`. Empty when the start is air or already `new_slot`.
pub fn flood_changes(grid: &VoxelGrid, start: IVec3, new_slot: u8) -> Vec<(IVec3, u8)> {
    if new_slot == 0 {
        return Vec::new();
    }
    flood_region(grid, start)
        .into_iter()
        .filter(|&cell| grid.get(cell) != new_slot)
        .map(|cell| (cell, new_slot))
        .collect()
}

/// Deterministic change plan for translating cells by an integer delta:
/// clear each source cell, then write its slot at the destination. Overlaps
/// and in-volume/out-of-volume destinations are resolved in a BTreeMap.
pub fn translate_changes(
    grid: &VoxelGrid,
    cells: &[IVec3],
    delta: IVec3,
) -> Vec<(IVec3, u8)> {
    let mut plan: BTreeMap<(i32, i32, i32), u8> = BTreeMap::new();
    // Remove every source first, then write destinations. Doing this in one
    // interleaved pass would let a later source clear a cell that an earlier
    // source had already moved into.
    for &cell in cells {
        if !grid.in_bounds(cell) {
            continue;
        }
        let slot = grid.get(cell);
        if slot == 0 {
            continue;
        }
        plan.insert((cell.z, cell.y, cell.x), 0);
    }
    for &cell in cells {
        if !grid.in_bounds(cell) {
            continue;
        }
        let slot = grid.get(cell);
        if slot == 0 {
            continue;
        }
        let dest = cell + delta;
        if grid.in_bounds(dest) {
            plan.insert((dest.z, dest.y, dest.x), slot);
        }
    }
    let mut changes: Vec<(IVec3, u8)> = plan
        .into_iter()
        .map(|((z, y, x), slot)| (IVec3::new(x, y, z), slot))
        .collect();
    changes.retain(|(cell, slot)| grid.get(*cell) != *slot);
    changes
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn line_is_inclusive_and_contiguous() {
        let cells = line(IVec3::new(0, 0, 0), IVec3::new(5, 2, 0));
        assert_eq!(cells.first(), Some(&IVec3::new(0, 0, 0)));
        assert_eq!(cells.last(), Some(&IVec3::new(5, 2, 0)));
        for window in cells.windows(2) {
            let d = (window[1] - window[0]).abs();
            assert!(d.max_element() <= 1, "line steps must be contiguous: {d:?}");
        }
    }

    #[test]
    fn line_handles_negative_direction_and_single_cell() {
        assert_eq!(line(IVec3::new(3, 3, 3), IVec3::new(3, 3, 3)), vec![IVec3::new(3, 3, 3)]);
        let cells = line(IVec3::new(4, 4, 4), IVec3::new(0, 0, 0));
        assert_eq!(cells.first(), Some(&IVec3::new(4, 4, 4)));
        assert_eq!(cells.last(), Some(&IVec3::new(0, 0, 0)));
    }

    #[test]
    fn cube_is_inclusive_box() {
        let cells = box_cells(IVec3::new(0, 0, 0), IVec3::new(1, 2, 3));
        assert_eq!(cells.len(), 2 * 3 * 4);
        assert!(cells.contains(&IVec3::new(1, 2, 3)));
    }

    #[test]
    fn sphere_in_cube_is_symmetric_and_inscribed() {
        let cells = ellipsoid_cells(IVec3::new(0, 0, 0), IVec3::new(4, 4, 4));
        assert!(cells.contains(&IVec3::new(2, 2, 2)), "centre included");
        assert!(!cells.contains(&IVec3::new(0, 0, 0)), "corner outside sphere");
        // Symmetry across the centre.
        for cell in &cells {
            let mirrored = IVec3::new(4 - cell.x, 4 - cell.y, 4 - cell.z);
            assert!(cells.contains(&mirrored), "missing mirror of {cell:?}");
        }
    }

    #[test]
    fn degenerate_sphere_is_a_single_cell() {
        let cells = ellipsoid_cells(IVec3::new(3, 3, 3), IVec3::new(3, 3, 3));
        assert_eq!(cells, vec![IVec3::new(3, 3, 3)]);
    }

    #[test]
    fn planar_shapes_stay_on_one_plane() {
        let rect = rect_cells(IVec3::new(0, 5, 0), IVec3::new(3, 5, 3), 1);
        assert!(rect.iter().all(|cell| cell.y == 5));
        assert_eq!(rect.len(), 4 * 4);
        let ellipse = ellipse_cells(IVec3::new(0, 5, 0), IVec3::new(4, 5, 4), 1);
        assert!(ellipse.iter().all(|cell| cell.y == 5));
        assert!(!ellipse.contains(&IVec3::new(0, 5, 0)));
    }

    #[test]
    fn aspect_lock_matches_largest_extent() {
        let locked = lock_aspect(IVec3::new(0, 0, 0), IVec3::new(3, 1, -2));
        assert_eq!(locked, IVec3::new(3, 3, -3));
    }

    #[test]
    fn flood_finds_connected_same_slot_region() {
        let mut grid = VoxelGrid::new([32, 32, 32]);
        for x in 0..3 {
            grid.set(IVec3::new(x, 0, 0), 4);
        }
        grid.set(IVec3::new(2, 1, 0), 4);
        grid.set(IVec3::new(10, 0, 0), 4);
        let region = flood_region(&grid, IVec3::new(0, 0, 0));
        assert_eq!(region.len(), 4);
        assert!(region.contains(&IVec3::new(2, 1, 0)));
        assert!(!region.contains(&IVec3::new(10, 0, 0)));
    }

    #[test]
    fn flood_changes_mark_every_region_cell() {
        let mut grid = VoxelGrid::new([32, 32, 32]);
        grid.set(IVec3::new(0, 0, 0), 1);
        grid.set(IVec3::new(1, 0, 0), 1);
        let changes = flood_changes(&grid, IVec3::new(0, 0, 0), 2);
        assert_eq!(changes.len(), 2);
        assert!(changes.iter().all(|(_, slot)| *slot == 2));
    }

    #[test]
    fn translate_plan_clears_sources_and_moves_slots() {
        let mut grid = VoxelGrid::new([32, 32, 32]);
        grid.set(IVec3::new(1, 0, 0), 5);
        let changes = translate_changes(&grid, &[IVec3::new(1, 0, 0)], IVec3::new(2, 0, 0));
        assert!(changes.contains(&(IVec3::new(1, 0, 0), 0)));
        assert!(changes.contains(&(IVec3::new(3, 0, 0), 5)));
    }

    #[test]
    fn translate_overlap_is_deterministic() {
        let mut grid = VoxelGrid::new([32, 32, 32]);
        grid.set(IVec3::new(1, 0, 0), 1);
        grid.set(IVec3::new(2, 0, 0), 2);
        let changes = translate_changes(
            &grid,
            &[IVec3::new(1, 0, 0), IVec3::new(2, 0, 0)],
            IVec3::new(1, 0, 0),
        );
        // Cell 2 is first cleared then rewritten by the moving cell 1.
        assert!(changes.contains(&(IVec3::new(1, 0, 0), 0)));
        assert!(changes.contains(&(IVec3::new(2, 0, 0), 1)));
        assert!(changes.contains(&(IVec3::new(3, 0, 0), 2)));
    }
}
