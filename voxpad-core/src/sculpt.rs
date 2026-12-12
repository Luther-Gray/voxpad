//! Sculpt v2 (ROADMAP Phase 10): Blender-informed brushes plus Bisect.
//!
//! All per-cell rules are exact integer writes; the only floats are the brush
//! weights/falloffs, which are rounded before they touch the grid. Nothing here
//! needs Bevy, randomness or file state.

use crate::grid::VoxelGrid;
use crate::select::Mask;
use glam::{IVec3, Vec3};
use std::collections::{BTreeMap, HashMap, HashSet};

pub const MIN_RADIUS: u32 = 1;
pub const MAX_RADIUS: u32 = 32;
pub const DEFAULT_RADIUS: u32 = 4;
pub const DEFAULT_STRENGTH: f32 = 0.5;
pub const CLAY_STRIP_RATIO: f32 = 0.6;
pub const CREASE_DEPTH_LAYERS: u32 = 4;
pub const SMOOTH_ERODE_GENTLE: f32 = 4.0;
pub const SMOOTH_ERODE_STRONG: f32 = 12.0;
pub const SMOOTH_FILL_STRONG: f32 = 14.0;
pub const SMOOTH_FILL_GENTLE: f32 = 22.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SculptMode {
    ClayStrips,
    Bisect,
    Smooth,
    Crease,
    Grab,
    Flatten,
}

impl SculptMode {
    pub const ALL: [SculptMode; 6] = [
        SculptMode::ClayStrips,
        SculptMode::Bisect,
        SculptMode::Smooth,
        SculptMode::Crease,
        SculptMode::Grab,
        SculptMode::Flatten,
    ];

    pub fn label(self) -> &'static str {
        match self {
            SculptMode::ClayStrips => "Clay Strips",
            SculptMode::Bisect => "Bisect",
            SculptMode::Smooth => "Smooth",
            SculptMode::Crease => "Crease",
            SculptMode::Grab => "Grab",
            SculptMode::Flatten => "Flatten",
        }
    }

    pub fn description(self) -> &'static str {
        match self {
            SculptMode::ClayStrips => {
                "Elliptical clay strips along the stroke: valleys fill, peaks stay put."
            }
            SculptMode::Bisect => {
                "Lock a pivot, aim the screen line, click again to cut every visible layer."
            }
            SculptMode::Smooth => {
                "Graded neighbour smoothing; one-voxel sheets and struts are protected."
            }
            SculptMode::Crease => "Carve a sharp V-groove with a crisp centre and fast falloff.",
            SculptMode::Grab => "Grab-translate solids with a bell-weighted drag.",
            SculptMode::Flatten => {
                "Flatten protrusions and fill indentations toward the hit face plane."
            }
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SculptParams {
    pub radius: u32,
    pub strength: f32,
}

impl Default for SculptParams {
    fn default() -> Self {
        Self {
            radius: DEFAULT_RADIUS,
            strength: DEFAULT_STRENGTH,
        }
    }
}

impl SculptParams {
    pub fn radius_clamped(&self) -> u32 {
        self.radius.clamp(MIN_RADIUS, MAX_RADIUS)
    }

    pub fn strength_clamped(&self) -> f32 {
        if self.strength.is_finite() {
            self.strength.clamp(0.0, 1.0)
        } else {
            DEFAULT_STRENGTH
        }
    }
}

/// Blender's smooth preset in spirit: 1 at the centre, 0 at the rim.
pub fn falloff_bell(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    1.0 - (3.0 * t * t - 2.0 * t * t * t)
}

/// Crisp centre, fast fade: the crease profile.
pub fn falloff_spike(t: f32) -> f32 {
    let t = (1.0 - t).clamp(0.0, 1.0);
    t * t
}

#[inline]
fn lerp(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}

fn axis_normal(normal: IVec3) -> IVec3 {
    if normal.x != 0 {
        IVec3::X * normal.x.signum()
    } else if normal.y != 0 {
        IVec3::Y * normal.y.signum()
    } else if normal.z != 0 {
        IVec3::Z * normal.z.signum()
    } else {
        IVec3::Y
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
fn exposed(grid: &VoxelGrid, cell: IVec3, direction: IVec3) -> bool {
    let neighbor = cell + direction;
    !grid.in_bounds(neighbor) || grid.get(neighbor) == 0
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

/// A one-voxel sheet or strut has two opposite exposed faces; smoothing must
/// never erode those (the voxel analog of Blender's boundary preservation).
fn has_opposite_exposed_faces(grid: &VoxelGrid, cell: IVec3) -> bool {
    [IVec3::X, IVec3::Y, IVec3::Z]
        .into_iter()
        .any(|axis| exposed(grid, cell, axis) && exposed(grid, cell, -axis))
}

/// Most frequent non-air neighbour slot; ties resolve to the smallest slot.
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

#[inline]
fn cell_distance(cell: IVec3, center: IVec3) -> f32 {
    (cell - center).as_vec3().length()
}

/// Clay Strips: elliptical footprint, height by bell falloff, skip solid
/// targets so valleys fill without balloons.
pub fn clay_strips_changes(
    grid: &VoxelGrid,
    center: IVec3,
    normal: IVec3,
    previous: Option<IVec3>,
    material: u8,
    params: SculptParams,
) -> Vec<(IVec3, u8)> {
    if material == 0 {
        return Vec::new();
    }
    let normal = axis_normal(normal);
    let radius = params.radius_clamped();
    let strength = params.strength_clamped();
    if strength <= 0.0 {
        return Vec::new();
    }
    let r = radius as f32;
    let n = normal.as_vec3();
    let stroke = previous.map_or(Vec3::ZERO, |prev| {
        let delta = (center - prev).as_vec3();
        delta - n * delta.dot(n)
    });
    let axis = stroke.try_normalize().unwrap_or(Vec3::ZERO);

    let mut plan: HashMap<IVec3, u8> = HashMap::new();
    for cell in brush_cells(center, radius) {
        if !grid.in_bounds(cell) || grid.get(cell) == 0 {
            continue;
        }
        if !exposed(grid, cell, normal) {
            continue;
        }
        let offset = (cell - center).as_vec3();
        let in_plane = offset - n * offset.dot(n);
        let along = if axis == Vec3::ZERO {
            0.0
        } else {
            in_plane.dot(axis)
        };
        let perp = (in_plane - axis * along).length();
        // Stationary stamps are circular at the full radius; moving stamps are
        // an ellipse with the major axis along the stroke and a 0.6 minor.
        let minor = if axis == Vec3::ZERO {
            r
        } else {
            (r * CLAY_STRIP_RATIO).max(0.5)
        };
        let ellipse = (along / r).powi(2) + (perp / minor).powi(2);
        if ellipse > 1.0 {
            continue;
        }
        let t = ellipse.sqrt();
        let height = (strength * r * falloff_bell(t)).round() as i32;
        for layer in 1..=height {
            let target = cell + normal * layer;
            if grid.in_bounds(target) && grid.get(target) == 0 {
                plan.insert(target, material);
            }
        }
    }
    let mut out: Vec<(IVec3, u8)> = plan.into_iter().collect();
    out.sort_by_key(|(cell, _)| (cell.z, cell.y, cell.x));
    out
}

/// Graded smoothing with thin-feature immunity.
pub fn smooth_changes(
    grid: &VoxelGrid,
    center: IVec3,
    params: SculptParams,
) -> Vec<(IVec3, u8)> {
    let radius = params.radius_clamped();
    let strength = params.strength_clamped();
    if strength <= 0.0 {
        return Vec::new();
    }
    let r = radius as f32;
    let mut changes = Vec::new();
    for cell in brush_cells(center, radius) {
        if !grid.in_bounds(cell) {
            continue;
        }
        let t = (cell_distance(cell, center) / r).clamp(0.0, 1.0);
        let w = falloff_bell(t) * strength;
        let slot = grid.get(cell);
        let neighbors = solid_neighbors(grid, cell);
        if slot != 0 {
            if has_opposite_exposed_faces(grid, cell) {
                continue;
            }
            let threshold = lerp(SMOOTH_ERODE_GENTLE, SMOOTH_ERODE_STRONG, w);
            if (neighbors as f32) <= threshold {
                changes.push((cell, 0));
            }
        } else {
            let threshold = lerp(SMOOTH_FILL_STRONG, SMOOTH_FILL_GENTLE, w);
            if (neighbors as f32) >= threshold {
                if let Some(material) = modal_neighbor_slot(grid, cell) {
                    changes.push((cell, material));
                }
            }
        }
    }
    changes.sort_by_key(|(cell, _)| (cell.z, cell.y, cell.x));
    changes
}

/// Crease: sharp V-groove of `round(CREASE_DEPTH_LAYERS × strength × spike)`
/// layers removed inward from every exposed cell in the footprint.
pub fn crease_changes(
    grid: &VoxelGrid,
    center: IVec3,
    normal: IVec3,
    params: SculptParams,
) -> Vec<(IVec3, u8)> {
    let normal = axis_normal(normal);
    let radius = params.radius_clamped();
    let strength = params.strength_clamped();
    if strength <= 0.0 {
        return Vec::new();
    }
    let r = radius as f32;
    let mut touched: HashSet<IVec3> = HashSet::new();
    for cell in brush_cells(center, radius) {
        if !grid.in_bounds(cell) || grid.get(cell) == 0 || !exposed(grid, cell, normal) {
            continue;
        }
        let t = (cell_distance(cell, center) / r).clamp(0.0, 1.0);
        let depth = (CREASE_DEPTH_LAYERS as f32 * strength * falloff_spike(t)).round() as i32;
        for layer in 0..depth {
            let target = cell - normal * layer;
            if grid.in_bounds(target) && grid.get(target) != 0 {
                touched.insert(target);
            }
        }
    }
    let mut out: Vec<(IVec3, u8)> = touched.into_iter().map(|cell| (cell, 0)).collect();
    out.sort_by_key(|(cell, _)| (cell.z, cell.y, cell.x));
    out
}

/// Flatten toward the hit face plane: remove protruding layers and fill
/// indentations proportional to the bell falloff. Repeated stamps converge.
pub fn flatten_changes(
    grid: &VoxelGrid,
    center: IVec3,
    normal: IVec3,
    material: u8,
    params: SculptParams,
) -> Vec<(IVec3, u8)> {
    if material == 0 {
        return Vec::new();
    }
    let normal = axis_normal(normal);
    let radius = params.radius_clamped();
    let strength = params.strength_clamped();
    if strength <= 0.0 {
        return Vec::new();
    }
    let r = radius as f32;
    let mut plan: HashMap<IVec3, u8> = HashMap::new();
    for cell in brush_cells(center, radius) {
        if !grid.in_bounds(cell) || grid.get(cell) == 0 || !exposed(grid, cell, normal) {
            continue;
        }
        let t = (cell_distance(cell, center) / r).clamp(0.0, 1.0);
        let w = falloff_bell(t) * strength;
        let layers = (cell - center).dot(normal);
        if layers > 0 {
            let remove = (layers as f32 * w).round() as i32;
            for step in 0..remove {
                let target = cell - normal * step;
                if grid.in_bounds(target) && grid.get(target) != 0 {
                    plan.insert(target, 0);
                }
            }
        } else if layers < 0 {
            let add = ((-layers) as f32 * w).round() as i32;
            for step in 0..add {
                let target = cell + normal * (step + 1);
                if grid.in_bounds(target) && grid.get(target) == 0 {
                    plan.insert(target, material);
                }
            }
        }
    }
    let mut out: Vec<(IVec3, u8)> = plan.into_iter().collect();
    out.sort_by_key(|(cell, _)| (cell.z, cell.y, cell.x));
    out
}

/// One grabbed cell frozen at press time.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct GrabCell {
    pub origin: IVec3,
    pub slot: u8,
    pub weight: f32,
}

/// Frozen grab reference. `current` tracks where each grabbed cell currently
/// lives so the brush is rigid from the press positions, never cumulative.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct GrabState {
    pub cells: Vec<GrabCell>,
    pub current: Vec<IVec3>,
}

impl GrabState {
    pub fn is_empty(&self) -> bool {
        self.cells.is_empty()
    }
}

pub fn grab_capture(
    grid: &VoxelGrid,
    center: IVec3,
    params: SculptParams,
    mask: &Mask,
) -> GrabState {
    let radius = params.radius_clamped();
    let r = radius as f32;
    let mut cells: Vec<GrabCell> = brush_cells(center, radius)
        .into_iter()
        .filter(|&cell| grid.in_bounds(cell) && grid.get(cell) != 0 && mask.allows(cell))
        .filter_map(|cell| {
            let weight = falloff_bell((cell_distance(cell, center) / r).clamp(0.0, 1.0));
            // The rim contributes nothing; capturing it would make a zero-weight
            // cell block every cell behind it.
            (weight > 0.0).then_some(GrabCell {
                origin: cell,
                slot: grid.get(cell),
                weight,
            })
        })
        .collect();
    cells.sort_by_key(|cell| (cell.origin.z, cell.origin.y, cell.origin.x));
    let current = cells.iter().map(|cell| cell.origin).collect();
    GrabState { cells, current }
}

/// Apply the current total drag to the frozen grab. Centre cells move first;
/// a cell whose destination is held by a static voxel stays where it is.
pub fn grab_changes(
    grid: &VoxelGrid,
    state: &mut GrabState,
    delta: Vec3,
) -> Vec<(IVec3, u8)> {
    if state.cells.is_empty() || delta.length_squared() == 0.0 {
        return Vec::new();
    }
    let desired: Vec<IVec3> = state
        .cells
        .iter()
        .map(|cell| {
            let offset = delta * cell.weight;
            cell.origin
                + IVec3::new(
                    offset.x.round() as i32,
                    offset.y.round() as i32,
                    offset.z.round() as i32,
                )
        })
        .collect();

    // Every grabbed cell currently holds its `current` position. Movers are
    // processed centre-first so cell chains can follow into released space.
    let mut held: HashSet<IVec3> = state.current.iter().copied().collect();
    let mut released: HashSet<IVec3> = HashSet::new();
    let mut moves: Vec<usize> = (0..state.cells.len())
        .filter(|&index| desired[index] != state.current[index])
        .collect();
    // Front-of-the-drag first: a cell can only move once the cell it is
    // pushing into has vacated its spot. Ties go to the heavier (central) cell.
    let direction = delta.try_normalize().unwrap_or(Vec3::ZERO);
    moves.sort_by(|&a, &b| {
        let front = desired[b]
            .as_vec3()
            .dot(direction)
            .total_cmp(&desired[a].as_vec3().dot(direction));
        front.then_with(|| {
            state.cells[b]
                .weight
                .total_cmp(&state.cells[a].weight)
                .then_with(|| {
                    let ca = state.cells[a].origin;
                    let cb = state.cells[b].origin;
                    (ca.z, ca.y, ca.x).cmp(&(cb.z, cb.y, cb.x))
                })
        })
    });

    let mut confirmed: Vec<usize> = Vec::new();
    let mut claimed: HashSet<IVec3> = HashSet::new();
    for index in moves {
        let target = desired[index];
        if !grid.in_bounds(target) || claimed.contains(&target) {
            continue;
        }
        let free = released.contains(&target) || (!held.contains(&target) && grid.get(target) == 0);
        if !free {
            continue;
        }
        claimed.insert(target);
        confirmed.push(index);
        let from = state.current[index];
        held.remove(&from);
        released.insert(from);
    }

    let mut changes: HashMap<IVec3, u8> = HashMap::new();
    for &index in &confirmed {
        changes.insert(state.current[index], 0);
    }
    for &index in &confirmed {
        let target = desired[index];
        changes.insert(target, state.cells[index].slot);
        state.current[index] = target;
    }
    let mut out: Vec<(IVec3, u8)> = changes
        .into_iter()
        .filter(|(cell, slot)| grid.get(*cell) != *slot)
        .collect();
    out.sort_by_key(|(cell, _)| (cell.z, cell.y, cell.x));
    out
}

/// A cut plane in world space. Positive distance is the keep side.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BisectPlane {
    pub normal: Vec3,
    pub point: Vec3,
}

impl BisectPlane {
    /// Signed distance of a voxel centre. Positive = keep.
    pub fn signed_distance(&self, cell: IVec3) -> f32 {
        self.normal
            .dot(cell.as_vec3() + Vec3::splat(0.5) - self.point)
    }

    /// Cell is on the discard side (strictly). Cells exactly on the plane stay.
    pub fn discards(&self, cell: IVec3) -> bool {
        self.signed_distance(cell) < 0.0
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

/// Raw removals for one layer: solid cells on the discard side, masks immune.
pub fn bisect_removals(
    grid: &VoxelGrid,
    plane: &BisectPlane,
    mask: &Mask,
) -> Vec<(IVec3, u8)> {
    let mut out = Vec::new();
    for (cell, _) in grid.occupied_sorted() {
        if plane.discards(cell) && mask.allows(cell) {
            out.push((cell, 0));
        }
    }
    out
}

/// One-voxel seal on the wound: keep-side empty cells 6-adjacent to a removed
/// solid. Deduplicated and sorted; masked cells are skipped.
pub fn bisect_cap_cells(
    composite: &VoxelGrid,
    removed: &[IVec3],
    plane: &BisectPlane,
    mask: &Mask,
) -> Vec<IVec3> {
    let removed: HashSet<IVec3> = removed.iter().copied().collect();
    let mut caps: HashSet<IVec3> = HashSet::new();
    for &cell in &removed {
        for direction in FACE_DIRS {
            let neighbor = cell + direction;
            if !composite.in_bounds(neighbor) || removed.contains(&neighbor) {
                continue;
            }
            if !plane.discards(neighbor)
                && composite.get(neighbor) == 0
                && mask.allows(neighbor)
            {
                caps.insert(neighbor);
            }
        }
    }
    let mut out: Vec<IVec3> = caps.into_iter().collect();
    out.sort_by_key(|cell| (cell.z, cell.y, cell.x));
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn grid() -> VoxelGrid {
        VoxelGrid::new([64, 64, 64])
    }

    fn params(radius: u32, strength: f32) -> SculptParams {
        SculptParams { radius, strength }
    }

    fn floor(grid: &mut VoxelGrid, y: i32, from: i32, to: i32) {
        for z in from..to {
            for x in from..to {
                grid.set(IVec3::new(x, y, z), 2);
            }
        }
    }

    #[test]
    fn falloff_curves_hit_the_pinned_endpoints() {
        assert!((falloff_bell(0.0) - 1.0).abs() < 1e-6);
        assert!(falloff_bell(1.0).abs() < 1e-6);
        assert!(falloff_bell(0.5) > 0.4 && falloff_bell(0.5) < 0.6);
        assert!((falloff_spike(0.0) - 1.0).abs() < 1e-6);
        assert!(falloff_spike(1.0).abs() < 1e-6);
        assert!(falloff_spike(0.5) < falloff_bell(0.5), "spike fades faster");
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
    fn clay_strips_raise_a_bell_around_the_stroke_axis() {
        let mut grid = grid();
        floor(&mut grid, 10, 8, 16);
        let center = IVec3::new(12, 10, 12);
        let previous = Some(IVec3::new(9, 10, 12));
        let p = params(3, 1.0);
        let changes = clay_strips_changes(&grid, center, IVec3::Y, previous, 4, p);
        assert!(!changes.is_empty());
        let height_at = |cell: IVec3| {
            changes
                .iter()
                .filter(|(target, _)| target.x == cell.x && target.z == cell.z)
                .count()
        };
        let center_height = height_at(center);
        assert_eq!(center_height, 3, "strength 1 × radius 3 at the centre");
        // Beyond the ellipse minor axis: no clay.
        assert_eq!(height_at(IVec3::new(12, 0, 15)), 0);
        // Solid targets are skipped.
        grid.set(IVec3::new(12, 11, 12), 2);
        let changes = clay_strips_changes(&grid, center, IVec3::Y, previous, 4, p);
        assert!(!changes.iter().any(|(cell, _)| *cell == IVec3::new(12, 11, 12)));
    }

    #[test]
    fn clay_strips_are_circular_when_stationary() {
        let mut grid = grid();
        floor(&mut grid, 10, 8, 16);
        let center = IVec3::new(12, 10, 12);
        let changes = clay_strips_changes(&grid, center, IVec3::Y, None, 4, params(3, 1.0));
        let east = changes
            .iter()
            .filter(|(cell, _)| cell.x > 12 && cell.y > 10 && cell.z == 12)
            .count();
        let north = changes
            .iter()
            .filter(|(cell, _)| cell.z > 12 && cell.y > 10 && cell.x == 12)
            .count();
        assert_eq!(east, north, "no stroke direction → circular footprint");
    }

    #[test]
    fn smooth_grading_and_thin_immunity() {
        let mut grid = grid();
        // 5³ block.
        for z in 8..13 {
            for y in 8..13 {
                for x in 8..13 {
                    grid.set(IVec3::new(x, y, z), 3);
                }
            }
        }
        // A free one-voxel-thick sheet within the brush radius: both Y faces
        // are exposed, so smoothing must leave it alone.
        for x in 8..13 {
            grid.set(IVec3::new(x, 6, 10), 3);
        }
        let sheet = IVec3::new(10, 6, 10);
        let changes = smooth_changes(&grid, IVec3::new(10, 10, 10), params(6, 1.0));
        assert!(
            !changes.iter().any(|(cell, _)| *cell == sheet),
            "opposite exposed faces protect sheets"
        );
        // A block corner has only a few neighbours and no opposite exposed
        // pair, so it erodes at full strength.
        let corner = IVec3::new(8, 8, 8);
        let changes = smooth_changes(&grid, IVec3::new(9, 9, 9), params(4, 1.0));
        assert!(changes.contains(&(corner, 0)));
    }

    #[test]
    fn smooth_fills_deep_pockets_with_modal_neighbour() {
        let mut grid = grid();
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
        let changes = smooth_changes(&grid, IVec3::new(10, 10, 10), params(2, 1.0));
        assert!(changes.contains(&(IVec3::new(10, 10, 10), 5)));
    }

    #[test]
    fn crease_depth_follows_the_spike_profile() {
        let mut grid = grid();
        // Thick block so the groove has layers to carve into.
        for y in 5..=10 {
            floor(&mut grid, y, 8, 16);
        }
        let center = IVec3::new(12, 10, 12);
        let changes = crease_changes(&grid, center, IVec3::Y, params(3, 1.0));
        let depth_at = |x: i32, z: i32| {
            changes
                .iter()
                .filter(|(cell, _)| cell.x == x && cell.z == z)
                .count()
        };
        assert_eq!(depth_at(12, 12), CREASE_DEPTH_LAYERS as usize);
        assert!(depth_at(15, 12) < depth_at(12, 12), "fade with distance");
        // Removal goes inward from the surface cell.
        assert!(changes.contains(&(IVec3::new(12, 10, 12), 0)));
        assert!(changes.contains(&(IVec3::new(12, 9, 12), 0)));
    }

    #[test]
    fn flatten_converges_on_the_hit_plane() {
        let mut grid = grid();
        floor(&mut grid, 10, 8, 16);
        // A 3-high bump next to the hit point.
        for y in 11..=13 {
            grid.set(IVec3::new(11, y, 12), 2);
        }
        let center = IVec3::new(10, 10, 12);
        let excess = |grid: &VoxelGrid| {
            (0..=6)
                .filter(|&y| grid.get(IVec3::new(11, 10 + y, 12)) != 0)
                .count()
        };
        let before = excess(&grid);
        let changes = flatten_changes(&grid, center, IVec3::Y, 2, params(6, 1.0));
        for (cell, slot) in &changes {
            grid.set(*cell, *slot);
        }
        let after = excess(&grid);
        assert!(after < before, "one full-strength stamp must lower the bump");
        // Repeated full-strength stamps keep lowering until flat.
        let p = params(6, 1.0);
        let mut previous = after;
        for _ in 0..8 {
            let changes = flatten_changes(&grid, center, IVec3::Y, 2, p);
            if changes.is_empty() {
                break;
            }
            for (cell, slot) in &changes {
                grid.set(*cell, *slot);
            }
            let now = excess(&grid);
            assert!(now <= previous, "flatten must be monotone");
            previous = now;
        }
        assert_eq!(previous, 1, "only the hit-layer column remains");
    }

    #[test]
    fn flatten_fills_an_indentation() {
        let mut grid = grid();
        for y in 10..=11 {
            floor(&mut grid, y, 8, 16);
        }
        // Remove the top layer next to the hit: a one-voxel-deep pit.
        grid.set(IVec3::new(11, 11, 12), 0);
        let changes = flatten_changes(
            &grid,
            IVec3::new(10, 11, 12),
            IVec3::Y,
            2,
            params(6, 1.0),
        );
        assert!(changes.contains(&(IVec3::new(11, 11, 12), 2)));
    }

    #[test]
    fn grab_is_weighted_and_rigid_from_the_press_positions() {
        let mut grid = grid();
        grid.set(IVec3::new(10, 10, 10), 6);
        grid.set(IVec3::new(8, 10, 10), 6);
        let mut state = grab_capture(&grid, IVec3::new(10, 10, 10), params(3, 1.0), &Mask::default());
        assert!(!state.is_empty());
        let center = state.cells.iter().position(|cell| cell.origin == IVec3::new(10, 10, 10)).unwrap();
        let edge = state.cells.iter().position(|cell| cell.origin == IVec3::new(8, 10, 10)).unwrap();
        assert!(state.cells[center].weight > state.cells[edge].weight);

        let changes = grab_changes(&grid, &mut state, Vec3::new(2.0, 0.0, 0.0));
        for (cell, slot) in &changes {
            grid.set(*cell, *slot);
        }
        assert_eq!(grid.get(IVec3::new(12, 10, 10)), 6, "centre moves the full 2");
        assert_eq!(grid.get(IVec3::new(10, 10, 10)), 0, "origin is vacated");
        assert_eq!(grid.get(IVec3::new(9, 10, 10)), 6, "edge cell lags");

        // Rigid reference: shrinking the drag moves relative to the press
        // position, not cumulatively from the last frame.
        let changes = grab_changes(&grid, &mut state, Vec3::new(1.0, 0.0, 0.0));
        for (cell, slot) in &changes {
            grid.set(*cell, *slot);
        }
        assert_eq!(grid.get(IVec3::new(11, 10, 10)), 6);
        assert_eq!(grid.get(IVec3::new(12, 10, 10)), 0);
    }

    #[test]
    fn grab_skips_occupied_destinations_deterministically() {
        let mut grid = grid();
        grid.set(IVec3::new(10, 10, 10), 6);
        // Static blocker outside the capture radius but in the drag path.
        grid.set(IVec3::new(13, 10, 10), 7);
        let mut state = grab_capture(&grid, IVec3::new(10, 10, 10), params(2, 1.0), &Mask::default());
        let changes = grab_changes(&grid, &mut state, Vec3::new(3.0, 0.0, 0.0));
        for (cell, slot) in &changes {
            grid.set(*cell, *slot);
        }
        assert_eq!(grid.get(IVec3::new(13, 10, 10)), 7, "blocker survives");
        assert_eq!(grid.get(IVec3::new(10, 10, 10)), 6, "grabbed cell holds");
    }

    #[test]
    fn bisect_classifies_and_caps_the_wound() {
        let mut floor_grid = grid();
        for x in 8..13 {
            for z in 8..13 {
                floor_grid.set(IVec3::new(x, 10, z), 4);
            }
        }
        let plane = BisectPlane {
            normal: Vec3::X,
            point: Vec3::new(10.5, 0.0, 0.0),
        };
        let removals = bisect_removals(&floor_grid, &plane, &Mask::default());
        assert!(removals.iter().all(|(cell, _)| cell.x <= 9), "{removals:?}");
        assert!(!removals.is_empty());

        // A thin wall: removing x=9 leaves x=10 empty, so it gets capped.
        let mut wall = grid();
        wall.set(IVec3::new(9, 10, 10), 4);
        let removed = vec![IVec3::new(9, 10, 10)];
        let caps = bisect_cap_cells(&wall, &removed, &plane, &Mask::default());
        assert!(caps.contains(&IVec3::new(10, 10, 10)));
    }

    #[test]
    fn bisect_honours_the_mask() {
        let mut grid = grid();
        for x in 8..12 {
            grid.set(IVec3::new(x, 10, 10), 4);
        }
        let mut mask = Mask::default();
        // Masks are an allow-list: only x=9 is editable, so x=8 is immune.
        mask.insert(IVec3::new(9, 10, 10));
        let plane = BisectPlane {
            normal: Vec3::X,
            point: Vec3::new(10.5, 0.0, 0.0),
        };
        let removals = bisect_removals(&grid, &plane, &mask);
        assert!(removals.iter().all(|(cell, _)| *cell != IVec3::new(8, 10, 10)));
    }
}
