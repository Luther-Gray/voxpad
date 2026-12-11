//! Sculpt operators (ROADMAP Phase 7). All rules are exact integer tests on
//! the 26-neighbourhood; nothing here needs Bevy, floats or randomness.

use crate::grid::VoxelGrid;
use crate::shapes::translate_changes;
use glam::IVec3;
use std::collections::BTreeMap;

pub const SMOOTH_ERODE_DEFAULT: u32 = 6;
pub const SMOOTH_FILL_DEFAULT: u32 = 18;
pub const CREASE_CUT_DEFAULT: u32 = 23;
pub const MIN_RADIUS: u32 = 1;
pub const MAX_RADIUS: u32 = 16;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SculptMode {
    BuildUp,
    Cut,
    Smooth,
    Crease,
    Move,
}

impl SculptMode {
    pub const ALL: [SculptMode; 5] = [
        SculptMode::BuildUp,
        SculptMode::Cut,
        SculptMode::Smooth,
        SculptMode::Crease,
        SculptMode::Move,
    ];

    pub fn label(self) -> &'static str {
        match self {
            SculptMode::BuildUp => "Build Up",
            SculptMode::Cut => "Cut",
            SculptMode::Smooth => "Smooth",
            SculptMode::Crease => "Crease",
            SculptMode::Move => "Move",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SculptParams {
    pub radius: u32,
    pub smooth_erode: u32,
    pub smooth_fill: u32,
    pub crease_cut: u32,
}

impl Default for SculptParams {
    fn default() -> Self {
        Self {
            radius: 3,
            smooth_erode: SMOOTH_ERODE_DEFAULT,
            smooth_fill: SMOOTH_FILL_DEFAULT,
            crease_cut: CREASE_CUT_DEFAULT,
        }
    }
}

impl SculptParams {
    pub fn radius_clamped(&self) -> u32 {
        self.radius.clamp(MIN_RADIUS, MAX_RADIUS)
    }
}

/// Brush cells within the integer sphere `dx² + dy² + dz² <= r²`.
pub fn brush_cells(center: IVec3, radius: u32) -> Vec<IVec3> {
    let r = i64::from(radius.clamp(MIN_RADIUS, MAX_RADIUS));
    let r2 = r * r;
    let mut out = Vec::new();
    for dz in -r..=r {
        for dy in -r..=r {
            for dx in -r..=r {
                if dx * dx + dy * dy + dz * dz <= r2 {
                    out.push(center + IVec3::new(dx as i32, dy as i32, dz as i32));
                }
            }
        }
    }
    out.sort_by_key(|c| (c.z, c.y, c.x));
    out
}

#[inline]
fn solid_neighbors(grid: &VoxelGrid, cell: IVec3) -> u32 {
    let mut count = 0;
    for dz in -1..=1 {
        for dy in -1..=1 {
            for dx in -1..=1 {
                if dx == 0 && dy == 0 && dz == 0 {
                    continue;
                }
                let neighbor = cell + IVec3::new(dx, dy, dz);
                if grid.in_bounds(neighbor) && grid.get(neighbor) != 0 {
                    count += 1;
                }
            }
        }
    }
    count
}

/// Most frequent non-air neighbour slot; ties resolve to the smallest slot
/// (deterministic).
fn modal_neighbor_slot(grid: &VoxelGrid, cell: IVec3) -> Option<u8> {
    let mut counts: BTreeMap<u8, u32> = BTreeMap::new();
    for dz in -1..=1 {
        for dy in -1..=1 {
            for dx in -1..=1 {
                if dx == 0 && dy == 0 && dz == 0 {
                    continue;
                }
                let neighbor = cell + IVec3::new(dx, dy, dz);
                if !grid.in_bounds(neighbor) {
                    continue;
                }
                let slot = grid.get(neighbor);
                if slot != 0 {
                    *counts.entry(slot).or_default() += 1;
                }
            }
        }
    }
    counts
        .into_iter()
        .max_by_key(|&(slot, count)| (count, std::cmp::Reverse(slot)))
        .map(|(slot, _)| slot)
}

/// Compute the changes a sculpt application would make. The caller applies
/// them through the stroke history (one entry per held gesture).
pub fn sculpt_changes(
    mode: SculptMode,
    grid: &VoxelGrid,
    center: IVec3,
    material: u8,
    drag: IVec3,
    params: SculptParams,
) -> Vec<(IVec3, u8)> {
    let radius = params.radius_clamped();
    match mode {
        SculptMode::BuildUp => {
            if material == 0 {
                return Vec::new();
            }
            let mut changes: Vec<(IVec3, u8)> = brush_cells(center, radius)
                .into_iter()
                .filter(|&cell| grid.in_bounds(cell) && grid.get(cell) != material)
                .map(|cell| (cell, material))
                .collect();
            changes.sort_by_key(|(cell, _)| (cell.z, cell.y, cell.x));
            changes
        }
        SculptMode::Cut => {
            let mut changes: Vec<(IVec3, u8)> = brush_cells(center, radius)
                .into_iter()
                .filter(|&cell| grid.in_bounds(cell) && grid.get(cell) != 0)
                .map(|cell| (cell, 0))
                .collect();
            changes.sort_by_key(|(cell, _)| (cell.z, cell.y, cell.x));
            changes
        }
        SculptMode::Smooth => {
            let mut changes = Vec::new();
            for cell in brush_cells(center, radius) {
                if !grid.in_bounds(cell) {
                    continue;
                }
                let slot = grid.get(cell);
                let neighbors = solid_neighbors(grid, cell);
                if slot != 0 {
                    if neighbors <= params.smooth_erode {
                        changes.push((cell, 0));
                    }
                } else if neighbors >= params.smooth_fill {
                    if let Some(material) = modal_neighbor_slot(grid, cell) {
                        changes.push((cell, material));
                    }
                }
            }
            changes.sort_by_key(|(cell, _)| (cell.z, cell.y, cell.x));
            changes
        }
        SculptMode::Crease => {
            let mut changes: Vec<(IVec3, u8)> = brush_cells(center, radius)
                .into_iter()
                .filter(|&cell| {
                    grid.in_bounds(cell)
                        && grid.get(cell) != 0
                        && solid_neighbors(grid, cell) >= params.crease_cut
                })
                .map(|cell| (cell, 0))
                .collect();
            changes.sort_by_key(|(cell, _)| (cell.z, cell.y, cell.x));
            changes
        }
        SculptMode::Move => {
            if drag == IVec3::ZERO {
                return Vec::new();
            }
            let cells: Vec<IVec3> = brush_cells(center, radius)
                .into_iter()
                .filter(|&cell| grid.in_bounds(cell) && grid.get(cell) != 0)
                .collect();
            translate_changes(grid, &cells, drag)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn grid() -> VoxelGrid {
        VoxelGrid::new([64, 64, 64])
    }

    fn params(radius: u32) -> SculptParams {
        SculptParams {
            radius,
            ..SculptParams::default()
        }
    }

    #[test]
    fn brush_cells_are_a_discrete_sphere() {
        let cells = brush_cells(IVec3::new(8, 8, 8), 1);
        assert_eq!(cells.len(), 7, "6 face neighbours + centre");
        let cells = brush_cells(IVec3::new(8, 8, 8), 16);
        assert!(cells.contains(&IVec3::new(8, 8, 8)));
        assert!(cells.len() > 10_000);
    }

    #[test]
    fn build_up_adds_material_sphere() {
        let mut grid = grid();
        let center = IVec3::new(10, 10, 10);
        let changes = sculpt_changes(
            SculptMode::BuildUp,
            &grid,
            center,
            4,
            IVec3::ZERO,
            params(1),
        );
        assert_eq!(changes.len(), 7);
        for (cell, slot) in &changes {
            assert_eq!(*slot, 4);
            grid.set(*cell, *slot);
        }
        assert_eq!(grid.get(center), 4);
    }

    #[test]
    fn cut_removes_solid_cells_only() {
        let mut grid = grid();
        let center = IVec3::new(10, 10, 10);
        grid.set(center, 3);
        grid.set(center + IVec3::X, 3);
        let changes = sculpt_changes(
            SculptMode::Cut,
            &grid,
            center,
            0,
            IVec3::ZERO,
            params(1),
        );
        assert_eq!(changes.len(), 2);
        assert!(changes.iter().all(|(_, slot)| *slot == 0));
    }

    #[test]
    fn smooth_erodes_thin_protrusion_and_keeps_dense_core() {
        let mut grid = grid();
        // Dense 5³ block.
        for z in 8..13 {
            for y in 8..13 {
                for x in 8..13 {
                    grid.set(IVec3::new(x, y, z), 3);
                }
            }
        }
        // Thin diagonal protrusion: it touches the core at one corner only.
        let protrusion = IVec3::new(13, 13, 13);
        grid.set(protrusion, 3);
        let changes = sculpt_changes(
            SculptMode::Smooth,
            &grid,
            IVec3::new(11, 11, 11),
            3,
            IVec3::ZERO,
            params(4),
        );
        assert!(changes.contains(&(protrusion, 0)), "thin protrusion erodes");
        assert!(
            !changes.contains(&(IVec3::new(10, 10, 10), 0)),
            "dense core is preserved"
        );
    }

    #[test]
    fn smooth_fills_deep_pocket_with_modal_neighbour() {
        let mut grid = grid();
        // 7³ block minus its centre: the pocket has 26 solid neighbours.
        for z in 7..14 {
            for y in 7..14 {
                for x in 7..14 {
                    let cell = IVec3::new(x, y, z);
                    if cell != IVec3::new(10, 10, 10) {
                        grid.set(cell, 5);
                    }
                }
            }
        }
        let changes = sculpt_changes(
            SculptMode::Smooth,
            &grid,
            IVec3::new(10, 10, 10),
            5,
            IVec3::ZERO,
            params(1),
        );
        assert!(changes.contains(&(IVec3::new(10, 10, 10), 5)));
    }

    #[test]
    fn crease_removes_only_dense_bulk() {
        let mut grid = grid();
        let interior = IVec3::new(10, 10, 10);
        for dz in -1..=1 {
            for dy in -1..=1 {
                for dx in -1..=1 {
                    grid.set(interior + IVec3::new(dx, dy, dz), 2);
                }
            }
        }
        let surface = IVec3::new(20, 10, 10);
        grid.set(surface, 2);
        let changes = sculpt_changes(
            SculptMode::Crease,
            &grid,
            interior,
            2,
            IVec3::ZERO,
            params(2),
        );
        assert!(changes.contains(&(interior, 0)));
        assert!(!changes.iter().any(|(cell, _)| *cell == surface));
    }

    #[test]
    fn move_translates_every_solid_in_the_brush() {
        let mut grid = grid();
        let a = IVec3::new(10, 10, 10);
        let b = IVec3::new(11, 10, 10);
        grid.set(a, 6);
        grid.set(b, 6);
        let changes = sculpt_changes(
            SculptMode::Move,
            &grid,
            IVec3::new(10, 10, 10),
            6,
            IVec3::new(0, 2, 0),
            params(1),
        );
        assert!(changes.contains(&(a, 0)));
        assert!(changes.contains(&(b, 0)));
        assert!(changes.contains(&(a + IVec3::new(0, 2, 0), 6)));
        assert!(changes.contains(&(b + IVec3::new(0, 2, 0), 6)));
    }

    #[test]
    fn smooth_is_deterministic_for_tie_breaking() {
        let mut grid = grid();
        let cell = IVec3::new(10, 10, 10);
        // Surround the empty cell with equal counts of slots 2 and 4.
        let offsets = [
            IVec3::new(1, 0, 0),
            IVec3::new(-1, 0, 0),
            IVec3::new(0, 1, 0),
            IVec3::new(0, -1, 0),
        ];
        grid.set(cell + offsets[0], 4);
        grid.set(cell + offsets[1], 4);
        grid.set(cell + offsets[2], 2);
        grid.set(cell + offsets[3], 2);
        // 4 solid neighbours < fill threshold 18; lower the threshold for the
        // tie-break assertion.
        let p = SculptParams {
            radius: 1,
            smooth_fill: 4,
            smooth_erode: 0,
            ..SculptParams::default()
        };
        let changes = sculpt_changes(SculptMode::Smooth, &grid, cell, 2, IVec3::ZERO, p);
        assert!(changes.contains(&(cell, 2)), "smallest slot wins ties");
    }
}
