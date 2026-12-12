//! Selection, masks and extrusion (ROADMAP Phase 5). Masks gate editing
//! operations only; they are never consulted by export.

use crate::grid::VoxelGrid;
use crate::shapes::{flood_region, translate_changes};
use glam::IVec3;
use std::collections::{hash_map::Entry, HashMap, HashSet, VecDeque};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AabbSel {
    pub min: IVec3,
    pub max: IVec3,
}

impl AabbSel {
    pub fn from_corners(a: IVec3, b: IVec3) -> Self {
        Self {
            min: a.min(b),
            max: a.max(b),
        }
    }

    /// An AABB on a face plane (the drag rectangle tools use).
    pub fn on_plane(axis: usize, plane: i32, a: IVec3, b: IVec3) -> Self {
        let mut min = a.min(b);
        let mut max = a.max(b);
        min[axis] = plane;
        max[axis] = plane;
        Self { min, max }
    }

    pub fn contains(&self, cell: IVec3) -> bool {
        cell.cmpge(self.min).all() && cell.cmple(self.max).all()
    }

    pub fn volume(&self) -> u64 {
        let extent = self.max - self.min + IVec3::ONE;
        (extent.x.max(0) as u64) * (extent.y.max(0) as u64) * (extent.z.max(0) as u64)
    }

    pub fn cells(&self) -> Vec<IVec3> {
        let mut out = Vec::with_capacity(self.volume() as usize);
        for z in self.min.z..=self.max.z {
            for y in self.min.y..=self.max.y {
                for x in self.min.x..=self.max.x {
                    out.push(IVec3::new(x, y, z));
                }
            }
        }
        out
    }

    pub fn bottom(&self) -> IVec3 {
        self.min
    }

    pub fn top(&self) -> IVec3 {
        self.max
    }
}

/// How a new box/region combines with the existing selection.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SelectOp {
    Replace,
    Add,
    Subtract,
}

/// App-side guard: selections above this many cells are refused, so a box
/// drag across a huge volume cannot exhaust memory now that selections are
/// explicit sets rather than AABBs.
pub const SELECTION_CELL_LIMIT: usize = 2_000_000;

/// Explicit voxel selection: a real cell set, so flood selections and box
/// selections stay exact instead of collapsing to their bounds.
#[derive(Clone, Debug, Default)]
pub struct Selection {
    cells: HashSet<IVec3>,
}

impl Selection {
    pub fn is_empty(&self) -> bool {
        self.cells.is_empty()
    }

    pub fn len(&self) -> usize {
        self.cells.len()
    }

    pub fn clear(&mut self) {
        self.cells.clear();
    }

    pub fn insert(&mut self, cell: IVec3) {
        self.cells.insert(cell);
    }

    pub fn remove(&mut self, cell: IVec3) {
        self.cells.remove(&cell);
    }

    pub fn contains(&self, cell: IVec3) -> bool {
        self.cells.contains(&cell)
    }

    pub fn cells(&self) -> impl Iterator<Item = &IVec3> {
        self.cells.iter()
    }

    pub fn from_aabb(aabb: AabbSel) -> Self {
        let mut out = Self::default();
        out.add_aabb(aabb);
        out
    }

    pub fn add_aabb(&mut self, aabb: AabbSel) {
        for z in aabb.min.z..=aabb.max.z {
            for y in aabb.min.y..=aabb.max.y {
                for x in aabb.min.x..=aabb.max.x {
                    self.cells.insert(IVec3::new(x, y, z));
                }
            }
        }
    }

    pub fn remove_aabb(&mut self, aabb: AabbSel) {
        for z in aabb.min.z..=aabb.max.z {
            for y in aabb.min.y..=aabb.max.y {
                for x in aabb.min.x..=aabb.max.x {
                    self.cells.remove(&IVec3::new(x, y, z));
                }
            }
        }
    }

    /// Combine a box with `base` using `op` (the drag-preview operation).
    pub fn apply_aabb(base: &Selection, aabb: AabbSel, op: SelectOp) -> Self {
        match op {
            SelectOp::Replace => Self::from_aabb(aabb),
            SelectOp::Add => {
                let mut out = base.clone();
                out.add_aabb(aabb);
                out
            }
            SelectOp::Subtract => {
                let mut out = base.clone();
                out.remove_aabb(aabb);
                out
            }
        }
    }

    /// Combine an explicit cell list (e.g. a flood region) with `base`.
    pub fn apply_cells(base: &Selection, cells: &[IVec3], op: SelectOp) -> Self {
        let mut out = match op {
            SelectOp::Replace => Self::default(),
            SelectOp::Add | SelectOp::Subtract => base.clone(),
        };
        for &cell in cells {
            match op {
                SelectOp::Subtract => out.cells.remove(&cell),
                SelectOp::Replace | SelectOp::Add => out.cells.insert(cell),
            };
        }
        out
    }

    pub fn add_fuzzy(&mut self, grid: &VoxelGrid, start: IVec3) {
        for cell in flood_region(grid, start) {
            self.cells.insert(cell);
        }
    }

    pub fn remove_fuzzy(&mut self, grid: &VoxelGrid, start: IVec3) {
        for cell in flood_region(grid, start) {
            self.cells.remove(&cell);
        }
    }

    pub fn bounds(&self) -> Option<AabbSel> {
        let mut iter = self.cells.iter().copied();
        let first = iter.next()?;
        let mut sel = AabbSel {
            min: first,
            max: first,
        };
        for cell in iter {
            sel.min = sel.min.min(cell);
            sel.max = sel.max.max(cell);
        }
        Some(sel)
    }

    /// Shift every selected cell. Callers clamp to the volume afterwards.
    pub fn translate(&mut self, delta: IVec3) {
        if delta == IVec3::ZERO {
            return;
        }
        self.cells = self.cells.drain().map(|cell| cell + delta).collect();
    }

    /// Drop cells outside the volume (the set equivalent of clamping an AABB).
    pub fn retain_in_bounds(&mut self, dims: [u16; 3]) {
        let max = IVec3::new(
            dims[0] as i32 - 1,
            dims[1] as i32 - 1,
            dims[2] as i32 - 1,
        );
        self.cells
            .retain(|cell| cell.cmpge(IVec3::ZERO).all() && cell.cmple(max).all());
    }

    /// Selected cells that currently hold a solid voxel, in deterministic order.
    pub fn solid_cells(&self, grid: &VoxelGrid) -> Vec<IVec3> {
        let mut out: Vec<IVec3> = self
            .cells
            .iter()
            .copied()
            .filter(|&cell| grid.in_bounds(cell) && grid.get(cell) != 0)
            .collect();
        out.sort_by_key(|cell| (cell.z, cell.y, cell.x));
        out
    }

    /// Crease edges of the selection surface: boundary faces whose shared edge
    /// changes direction. Coplanar interior edges are dropped, so a box reads
    /// as its outline and a flood region as its true voxel silhouette.
    pub fn outline_edges(&self) -> Vec<(IVec3, IVec3)> {
        #[derive(Clone, Copy)]
        struct EdgeInfo {
            normal: IVec3,
            faces: u8,
            mixed: bool,
        }

        let mut edges: HashMap<(IVec3, IVec3), EdgeInfo> = HashMap::new();
        for &cell in &self.cells {
            for normal in FACE_DIRS {
                if self.cells.contains(&(cell + normal)) {
                    continue;
                }
                let corners = face_corners(cell, normal);
                for index in 0..4 {
                    let a = corners[index];
                    let b = corners[(index + 1) % 4];
                    let key = if a.cmple(b).all() { (a, b) } else { (b, a) };
                    match edges.entry(key) {
                        Entry::Occupied(mut entry) => {
                            let info = entry.get_mut();
                            info.faces = info.faces.saturating_add(1);
                            if info.normal != normal {
                                info.mixed = true;
                            }
                        }
                        Entry::Vacant(entry) => {
                            entry.insert(EdgeInfo {
                                normal,
                                faces: 1,
                                mixed: false,
                            });
                        }
                    }
                }
            }
        }

        let mut out: Vec<(IVec3, IVec3)> = edges
            .into_iter()
            .filter(|(_, info)| info.faces == 1 || info.mixed)
            .map(|(edge, _)| edge)
            .collect();
        out.sort_by_key(|(a, b)| (a.z, a.y, a.x, b.z, b.y, b.x));
        out
    }
}

const FACE_DIRS: [IVec3; 6] = [
    IVec3::X,
    IVec3::NEG_X,
    IVec3::Y,
    IVec3::NEG_Y,
    IVec3::Z,
    IVec3::NEG_Z,
];

/// The four corners of `cell`'s face in `normal`, in ring order.
fn face_corners(cell: IVec3, normal: IVec3) -> [IVec3; 4] {
    let (x, y, z) = (cell.x, cell.y, cell.z);
    let (x1, y1, z1) = (x + 1, y + 1, z + 1);
    match (normal.x, normal.y, normal.z) {
        (1, 0, 0) => [
            IVec3::new(x1, y, z),
            IVec3::new(x1, y1, z),
            IVec3::new(x1, y1, z1),
            IVec3::new(x1, y, z1),
        ],
        (-1, 0, 0) => [
            IVec3::new(x, y, z),
            IVec3::new(x, y, z1),
            IVec3::new(x, y1, z1),
            IVec3::new(x, y1, z),
        ],
        (0, 1, 0) => [
            IVec3::new(x, y1, z),
            IVec3::new(x, y1, z1),
            IVec3::new(x1, y1, z1),
            IVec3::new(x1, y1, z),
        ],
        (0, -1, 0) => [
            IVec3::new(x, y, z),
            IVec3::new(x1, y, z),
            IVec3::new(x1, y, z1),
            IVec3::new(x, y, z1),
        ],
        (0, 0, 1) => [
            IVec3::new(x, y, z1),
            IVec3::new(x1, y, z1),
            IVec3::new(x1, y1, z1),
            IVec3::new(x, y1, z1),
        ],
        _ => [
            IVec3::new(x, y, z),
            IVec3::new(x, y1, z),
            IVec3::new(x1, y1, z),
            IVec3::new(x1, y, z),
        ],
    }
}

/// Monotonic selection of grid cells. Empty mask = unrestricted (no masking).
#[derive(Clone, Debug, Default)]
pub struct Mask {
    cells: HashSet<IVec3>,
}

impl Mask {
    pub fn is_empty(&self) -> bool {
        self.cells.is_empty()
    }

    pub fn len(&self) -> usize {
        self.cells.len()
    }

    pub fn clear(&mut self) {
        self.cells.clear();
    }

    pub fn insert(&mut self, cell: IVec3) {
        self.cells.insert(cell);
    }

    pub fn remove(&mut self, cell: IVec3) {
        self.cells.remove(&cell);
    }

    pub fn contains(&self, cell: IVec3) -> bool {
        self.cells.contains(&cell)
    }

    /// Empty masks allow every edit; a non-empty mask is an allow-list.
    pub fn allows(&self, cell: IVec3) -> bool {
        self.cells.is_empty() || self.cells.contains(&cell)
    }

    pub fn add_fuzzy(&mut self, grid: &VoxelGrid, start: IVec3) {
        for cell in flood_region(grid, start) {
            self.cells.insert(cell);
        }
    }

    pub fn remove_fuzzy(&mut self, grid: &VoxelGrid, start: IVec3) {
        for cell in flood_region(grid, start) {
            self.cells.remove(&cell);
        }
    }

    pub fn cells(&self) -> impl Iterator<Item = &IVec3> {
        self.cells.iter()
    }

    pub fn bounds(&self) -> Option<AabbSel> {
        let mut iter = self.cells.iter().copied();
        let first = iter.next()?;
        let mut sel = AabbSel {
            min: first,
            max: first,
        };
        for cell in iter {
            sel.min = sel.min.min(cell);
            sel.max = sel.max.max(cell);
        }
        Some(sel)
    }
}

/// Connected exposed-face region under a hit face (ROADMAP Phase 5
/// "face-region pull"). All cells share the start cell's material and are
/// edge-connected on the plane perpendicular to `normal`; every cell must have
/// air (or the volume edge) on its `normal` side.
pub fn connected_face_region(
    grid: &VoxelGrid,
    start: IVec3,
    normal: IVec3,
    limit: usize,
) -> Vec<IVec3> {
    if normal == IVec3::ZERO || !grid.in_bounds(start) {
        return Vec::new();
    }
    let axis = if normal.x != 0 {
        0
    } else if normal.y != 0 {
        1
    } else if normal.z != 0 {
        2
    } else {
        return Vec::new();
    };
    let slot = grid.get(start);
    if slot == 0 {
        return Vec::new();
    }
    let step = IVec3::new(
        normal.x.signum(),
        normal.y.signum(),
        normal.z.signum(),
    );
    let (u, v) = match axis {
        0 => (IVec3::Y, IVec3::Z),
        1 => (IVec3::X, IVec3::Z),
        _ => (IVec3::X, IVec3::Y),
    };

    let exposed = |cell: IVec3| {
        grid.in_bounds(cell)
            && grid.get(cell) == slot
            && {
                let neighbor = cell + step;
                !grid.in_bounds(neighbor) || grid.get(neighbor) == 0
            }
    };
    if !exposed(start) {
        return Vec::new();
    }

    let mut seen = HashSet::new();
    let mut queue = VecDeque::new();
    seen.insert(start);
    queue.push_back(start);
    let mut out = Vec::new();
    while let Some(cell) = queue.pop_front() {
        out.push(cell);
        if out.len() >= limit {
            break;
        }
        for offset in [u, -u, v, -v] {
            let next = cell + offset;
            if !seen.contains(&next) && exposed(next) {
                seen.insert(next);
                queue.push_back(next);
            }
        }
    }
    out.sort_by_key(|cell| (cell.z, cell.y, cell.x));
    out
}

/// Discrete extrude. Positive distance pulls `material` outward along the
/// face normal one layer per step; negative distance carves the same layers
/// out. The region is the selected face cells (usually one voxel thick).
pub fn extrude_changes(
    grid: &VoxelGrid,
    region: &[IVec3],
    normal: IVec3,
    distance: i32,
    material: u8,
) -> Vec<(IVec3, u8)> {
    if distance == 0 || normal == IVec3::ZERO {
        return Vec::new();
    }
    let mut out = Vec::new();
    let steps = distance.unsigned_abs();
    if distance > 0 {
        if material == 0 {
            return Vec::new();
        }
        for step in 1..=steps {
            for &cell in region {
                let target = cell + normal * step as i32;
                if grid.in_bounds(target) && grid.get(target) != material {
                    out.push((target, material));
                }
            }
        }
    } else {
        for step in 1..=steps {
            for &cell in region {
                let target = cell + normal * step as i32;
                if grid.in_bounds(target) && grid.get(target) != 0 {
                    out.push((target, 0));
                }
            }
        }
    }
    out.sort_by_key(|(cell, _)| (cell.z, cell.y, cell.x));
    out.dedup_by_key(|(cell, _)| *cell);
    out
}

/// Move every solid cell in `cells` by `delta`.
pub fn move_changes(grid: &VoxelGrid, cells: &[IVec3], delta: IVec3) -> Vec<(IVec3, u8)> {
    translate_changes(grid, cells, delta)
}

/// Arrow-key nudge mapping pinned by the roadmap: ←/→ X, ↑/↓ Z, Shift+↑/↓ Y.
pub fn nudge_delta(left: bool, right: bool, up: bool, down: bool, shift: bool) -> IVec3 {
    let mut delta = IVec3::ZERO;
    if right {
        delta.x += 1;
    }
    if left {
        delta.x -= 1;
    }
    if up {
        if shift {
            delta.y += 1;
        } else {
            delta.z -= 1;
        }
    }
    if down {
        if shift {
            delta.y -= 1;
        } else {
            delta.z += 1;
        }
    }
    delta
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn aabb_contains_and_volume() {
        let sel = AabbSel::from_corners(IVec3::new(2, 2, 2), IVec3::new(0, 0, 0));
        assert_eq!(sel.min, IVec3::ZERO);
        assert_eq!(sel.max, IVec3::splat(2));
        assert_eq!(sel.volume(), 27);
        assert!(sel.contains(IVec3::new(1, 1, 1)));
        assert!(!sel.contains(IVec3::new(3, 0, 0)));
    }

    #[test]
    fn plane_selection_has_unit_thickness() {
        let sel = AabbSel::on_plane(1, 5, IVec3::new(0, 9, 0), IVec3::new(3, 2, 3));
        assert_eq!(sel.min.y, 5);
        assert_eq!(sel.max.y, 5);
        assert_eq!(sel.volume(), 16);
    }

    #[test]
    fn empty_mask_allows_everything() {
        let mask = Mask::default();
        assert!(mask.allows(IVec3::new(9, 9, 9)));
    }

    #[test]
    fn non_empty_mask_is_an_allow_list() {
        let mut mask = Mask::default();
        mask.insert(IVec3::new(1, 2, 3));
        assert!(mask.allows(IVec3::new(1, 2, 3)));
        assert!(!mask.allows(IVec3::new(4, 5, 6)));
        mask.remove(IVec3::new(1, 2, 3));
        assert!(mask.is_empty());
    }

    #[test]
    fn fuzzy_mask_follows_connected_region() {
        let mut grid = VoxelGrid::new([32, 32, 32]);
        grid.set(IVec3::new(0, 0, 0), 1);
        grid.set(IVec3::new(1, 0, 0), 1);
        grid.set(IVec3::new(5, 0, 0), 1);
        let mut mask = Mask::default();
        mask.add_fuzzy(&grid, IVec3::new(0, 0, 0));
        assert_eq!(mask.len(), 2);
        assert!(mask.contains(IVec3::new(1, 0, 0)));
        assert!(!mask.contains(IVec3::new(5, 0, 0)));
    }

    #[test]
    fn face_region_finds_connected_exposed_plate() {
        let mut grid = VoxelGrid::new([32, 32, 32]);
        for z in 2..5 {
            for x in 2..5 {
                grid.set(IVec3::new(x, 0, z), 3);
            }
        }
        // Separate island, same material.
        grid.set(IVec3::new(10, 0, 10), 3);
        let region = connected_face_region(&grid, IVec3::new(3, 0, 3), IVec3::Y, 1000);
        assert_eq!(region.len(), 9);
        assert!(region.contains(&IVec3::new(2, 0, 2)));
        assert!(!region.contains(&IVec3::new(10, 0, 10)));
    }

    #[test]
    fn face_region_stops_at_material_boundary_and_capped_faces() {
        let mut grid = VoxelGrid::new([32, 32, 32]);
        for x in 0..3 {
            grid.set(IVec3::new(x, 0, 0), 1);
        }
        grid.set(IVec3::new(3, 0, 0), 2);
        // Cap the +Y face of the first cell: it is no longer exposed.
        grid.set(IVec3::new(0, 1, 0), 1);
        let region = connected_face_region(&grid, IVec3::new(1, 0, 0), IVec3::Y, 1000);
        assert_eq!(region, vec![IVec3::new(1, 0, 0), IVec3::new(2, 0, 0)]);
    }

    #[test]
    fn face_region_respects_limit() {
        let mut grid = VoxelGrid::new([32, 32, 32]);
        for z in 0..8 {
            for x in 0..8 {
                grid.set(IVec3::new(x, 0, z), 1);
            }
        }
        let region = connected_face_region(&grid, IVec3::new(4, 0, 4), IVec3::Y, 5);
        assert_eq!(region.len(), 5);
    }

    #[test]
    fn extrude_pulls_layers_outward() {
        let mut grid = VoxelGrid::new([32, 32, 32]);
        let face = IVec3::new(4, 0, 4);
        grid.set(face, 3);
        let changes = extrude_changes(&grid, &[face], IVec3::Y, 2, 3);
        assert!(changes.contains(&(IVec3::new(4, 1, 4), 3)));
        assert!(changes.contains(&(IVec3::new(4, 2, 4), 3)));
        assert_eq!(changes.len(), 2);
    }

    #[test]
    fn negative_extrude_carves_inward() {
        let mut grid = VoxelGrid::new([32, 32, 32]);
        let face = IVec3::new(4, 0, 4);
        for y in 0..3 {
            grid.set(IVec3::new(4, y, 4), 3);
        }
        let changes = extrude_changes(&grid, &[face], IVec3::Y, -2, 3);
        assert!(changes.contains(&(IVec3::new(4, 1, 4), 0)));
        assert!(changes.contains(&(IVec3::new(4, 2, 4), 0)));
    }

    #[test]
    fn mask_is_irrelevant_to_export_helpers() {
        // Export uses grid contents only; this test documents that no mask
        // parameter exists on the data path.
        let mut grid = VoxelGrid::new([32, 32, 32]);
        grid.set(IVec3::new(0, 0, 0), 1);
        let mut mask = Mask::default();
        mask.insert(IVec3::new(9, 9, 9));
        assert!(mask.allows(IVec3::new(9, 9, 9)));
        assert_eq!(grid.occupied_sorted().len(), 1);
    }

    #[test]
    fn nudge_mapping_matches_roadmap() {
        assert_eq!(nudge_delta(false, true, false, false, false), IVec3::X);
        assert_eq!(nudge_delta(true, false, false, false, false), -IVec3::X);
        assert_eq!(nudge_delta(false, false, true, false, false), -IVec3::Z);
        assert_eq!(nudge_delta(false, false, false, true, false), IVec3::Z);
        assert_eq!(nudge_delta(false, false, true, false, true), IVec3::Y);
        assert_eq!(nudge_delta(false, false, false, true, true), -IVec3::Y);
    }

    #[test]
    fn move_changes_translate_selected_solids() {
        let mut grid = VoxelGrid::new([32, 32, 32]);
        grid.set(IVec3::new(1, 1, 1), 2);
        grid.set(IVec3::new(2, 1, 1), 2);
        let cells = [IVec3::new(1, 1, 1), IVec3::new(2, 1, 1)];
        let changes = move_changes(&grid, &cells, IVec3::Z);
        assert!(changes.contains(&(IVec3::new(1, 1, 1), 0)));
        assert!(changes.contains(&(IVec3::new(1, 1, 2), 2)));
        assert!(changes.contains(&(IVec3::new(2, 1, 2), 2)));
    }

    #[test]
    fn selection_box_ops_replace_add_and_subtract() {
        let base = Selection::from_aabb(AabbSel::from_corners(
            IVec3::new(0, 0, 0),
            IVec3::new(1, 1, 1),
        ));
        assert_eq!(base.len(), 8);

        let add = AabbSel::from_corners(IVec3::new(2, 0, 0), IVec3::new(2, 0, 0));
        let added = Selection::apply_aabb(&base, add, SelectOp::Add);
        assert_eq!(added.len(), 9);
        assert!(added.contains(IVec3::new(2, 0, 0)));

        let removed = Selection::apply_aabb(&base, add, SelectOp::Subtract);
        assert_eq!(removed.len(), 8);

        let replaced = Selection::apply_aabb(&base, add, SelectOp::Replace);
        assert_eq!(replaced.len(), 1);
    }

    #[test]
    fn selection_cell_ops_match_box_ops() {
        let base = Selection::from_aabb(AabbSel::from_corners(
            IVec3::new(0, 0, 0),
            IVec3::new(1, 1, 1),
        ));
        let cells = [IVec3::new(2, 0, 0), IVec3::new(0, 0, 0)];
        let added = Selection::apply_cells(&base, &cells, SelectOp::Add);
        assert_eq!(added.len(), 9);
        let removed = Selection::apply_cells(&base, &cells, SelectOp::Subtract);
        assert_eq!(removed.len(), 7);
        assert!(!removed.contains(IVec3::new(0, 0, 0)));
        let replaced = Selection::apply_cells(&base, &cells, SelectOp::Replace);
        assert_eq!(replaced.len(), 2);
    }

    #[test]
    fn fuzzy_selection_keeps_the_true_region() {
        let mut grid = VoxelGrid::new([32, 32, 32]);
        grid.set(IVec3::new(0, 0, 0), 1);
        grid.set(IVec3::new(1, 0, 0), 1);
        grid.set(IVec3::new(5, 0, 0), 1);
        let mut selection = Selection::default();
        selection.add_fuzzy(&grid, IVec3::new(0, 0, 0));
        assert_eq!(selection.len(), 2);
        assert_eq!(
            selection.bounds().unwrap(),
            AabbSel::from_corners(IVec3::ZERO, IVec3::X)
        );
        selection.remove_fuzzy(&grid, IVec3::new(1, 0, 0));
        assert_eq!(selection.len(), 0);
    }

    #[test]
    fn selection_translate_and_clamp_to_the_volume() {
        let mut selection = Selection::from_aabb(AabbSel::from_corners(
            IVec3::new(29, 30, 30),
            IVec3::new(30, 31, 31),
        ));
        selection.translate(IVec3::new(2, 0, 0));
        selection.retain_in_bounds([32, 32, 32]);
        assert_eq!(selection.len(), 4);
        assert!(selection.contains(IVec3::new(31, 30, 30)));
        assert!(!selection.contains(IVec3::new(32, 30, 30)));
    }

    #[test]
    fn selection_outline_matches_voxel_box_creases() {
        // One voxel: 12 unit edges.
        let one = Selection::from_aabb(AabbSel::from_corners(IVec3::ZERO, IVec3::ZERO));
        assert_eq!(one.outline_edges().len(), 12);

        // Two voxels along X: the shared top/bottom edges are coplanar and
        // dropped, so the silhouette is a 2 × 1 × 1 box split into units.
        let pair = Selection::from_aabb(AabbSel::from_corners(IVec3::ZERO, IVec3::X));
        assert_eq!(pair.outline_edges().len(), 16);

        // 2 × 2 × 1 slab: 8 top + 8 bottom + 4 vertical unit edges.
        let slab = Selection::from_aabb(AabbSel::from_corners(
            IVec3::ZERO,
            IVec3::new(1, 0, 1),
        ));
        assert_eq!(slab.outline_edges().len(), 20);

        // 2³ cube: every box edge is two units long.
        let cube = Selection::from_aabb(AabbSel::from_corners(
            IVec3::ZERO,
            IVec3::splat(1),
        ));
        assert_eq!(cube.outline_edges().len(), 24);
    }

    #[test]
    fn selection_outline_is_deterministic() {
        let selection = Selection::from_aabb(AabbSel::from_corners(
            IVec3::new(-1, 0, 2),
            IVec3::new(1, 2, 2),
        ));
        let first = selection.outline_edges();
        let second = selection.outline_edges();
        assert_eq!(first, second);
        assert!(first.windows(2).all(|pair| {
            let a = pair[0];
            let b = pair[1];
            (a.0.z, a.0.y, a.0.x, a.1.z, a.1.y, a.1.x)
                <= (b.0.z, b.0.y, b.0.x, b.1.z, b.1.y, b.1.x)
        }));
    }
}
