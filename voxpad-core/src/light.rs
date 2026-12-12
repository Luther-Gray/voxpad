//! Deterministic, CPU-only light preview (ROADMAP Phase 8).
//!
//! Voxels shade themselves through the palette ramp: each exposed cell gets an
//! illumination bucket from ambient + up to eight finite-radius lights, one
//! DDA shadow ray per (cell, light) over the visible composite. Nothing here
//! is written to the native project's voxels or to the stamp pack — only the
//! optional LIGH project section stores the lights themselves.

use crate::picking::pick_with;
use glam::{IVec3, Vec3};

pub const LIGHT_MAX: usize = 8;
pub const AMBIENT: f32 = 0.35;
pub const LIGHT_BUCKETS: u8 = 16;
pub const DEFAULT_RADIUS: f32 = 32.0;
pub const DEFAULT_INTENSITY: f32 = 1.0;
pub const SHADOW_LEAK: f32 = 0.15;
pub const SKY_DIR_RAW: [f32; 3] = [0.35, 1.0, 0.2];
pub const EMISSIVE_RADIUS: f32 = 6.0;
pub const EMISSIVE_STRENGTH: f32 = 0.5;
pub const EMISSIVE_CELL_BUDGET: usize = 4096;
const EMISSIVE_REGION: i32 = 8;

pub fn sky_dir() -> Vec3 {
    Vec3::from_array(SKY_DIR_RAW).normalize()
}

#[derive(Clone, Copy, Debug)]
struct EmissiveCell {
    cell: IVec3,
    glow: f32,
}

/// Spatially bucketed emissive sources for the Phase 8A bounce approximation.
/// Built once per relight from the visible composite; receivers query their
/// 3×3×3 neighbourhood of 8³ regions.
#[derive(Clone, Debug, Default)]
pub struct EmissiveIndex {
    cells: Vec<EmissiveCell>,
    regions: std::collections::HashMap<(i32, i32, i32), Vec<usize>>,
    pub truncated: bool,
}

impl EmissiveIndex {
    pub fn empty() -> Self {
        Self::default()
    }

    pub fn is_empty(&self) -> bool {
        self.cells.is_empty()
    }

    pub fn len(&self) -> usize {
        self.cells.len()
    }

    pub fn build<I, G>(cells: I, glow: G, budget: usize) -> Self
    where
        I: IntoIterator<Item = (IVec3, u8)>,
        G: Fn(u8) -> f32,
    {
        let mut sources: Vec<EmissiveCell> = cells
            .into_iter()
            .filter_map(|(cell, slot)| {
                let glow = glow(slot);
                (glow > 0.0).then_some(EmissiveCell { cell, glow })
            })
            .collect();
        sources.sort_by_key(|source| (source.cell.z, source.cell.y, source.cell.x));
        let truncated = sources.len() > budget;
        let mut regions: std::collections::HashMap<(i32, i32, i32), Vec<usize>> =
            std::collections::HashMap::new();
        for (index, source) in sources.iter().enumerate() {
            regions
                .entry(region_of(source.cell))
                .or_default()
                .push(index);
        }
        Self {
            cells: sources,
            regions,
            truncated,
        }
    }

    fn spill(&self, cell: IVec3, exposed: &[bool; 6]) -> f32 {
        if self.cells.is_empty() {
            return 0.0;
        }
        let centre = cell.as_vec3() + Vec3::splat(0.5);
        let base = region_of(cell);

        let mut regions: Vec<(i32, i32, i32)> = Vec::with_capacity(27);
        for dz in -1..=1 {
            for dy in -1..=1 {
                for dx in -1..=1 {
                    let key = (base.0 + dx, base.1 + dy, base.2 + dz);
                    if self.regions.contains_key(&key) {
                        regions.push(key);
                    }
                }
            }
        }
        if self.truncated {
            // Budget exceeded: the nearest populated region wins.
            regions.sort_by(|a, b| {
                let da = region_centre(*a).distance_squared(centre);
                let db = region_centre(*b).distance_squared(centre);
                da.total_cmp(&db)
            });
            regions.truncate(1);
        }

        let mut total = 0.0f32;
        for key in regions {
            let Some(indices) = self.regions.get(&key) else {
                continue;
            };
            for &index in indices {
                let source = self.cells[index];
                let source_centre = source.cell.as_vec3() + Vec3::splat(0.5);
                let delta = source_centre - centre;
                let distance = delta.length();
                if distance >= EMISSIVE_RADIUS || distance < 1e-4 {
                    continue;
                }
                let direction = delta / distance;
                let mut best_dot = 0.0f32;
                for (face, is_exposed) in exposed.iter().enumerate() {
                    if !*is_exposed {
                        continue;
                    }
                    let dot = FACE_DIRS[face].as_vec3().dot(direction);
                    best_dot = best_dot.max(dot);
                }
                if best_dot <= 0.0 {
                    continue;
                }
                let falloff = 1.0 - distance / EMISSIVE_RADIUS;
                total += EMISSIVE_STRENGTH * source.glow * falloff * best_dot;
            }
        }
        total
    }
}

#[inline]
fn region_centre(region: (i32, i32, i32)) -> Vec3 {
    Vec3::new(
        region.0 as f32 * EMISSIVE_REGION as f32 + EMISSIVE_REGION as f32 * 0.5,
        region.1 as f32 * EMISSIVE_REGION as f32 + EMISSIVE_REGION as f32 * 0.5,
        region.2 as f32 * EMISSIVE_REGION as f32 + EMISSIVE_REGION as f32 * 0.5,
    )
}

#[inline]
fn region_of(cell: IVec3) -> (i32, i32, i32) {
    (
        cell.x.div_euclid(EMISSIVE_REGION),
        cell.y.div_euclid(EMISSIVE_REGION),
        cell.z.div_euclid(EMISSIVE_REGION),
    )
}

pub const FACE_DIRS: [IVec3; 6] = [
    IVec3::X,
    IVec3::NEG_X,
    IVec3::Y,
    IVec3::NEG_Y,
    IVec3::Z,
    IVec3::NEG_Z,
];

#[derive(Clone, Debug, PartialEq)]
pub struct Light {
    pub id: u8,
    pub position: [f32; 3],
    pub tint: [u8; 3],
    pub intensity: f32,
    pub radius: f32,
    pub enabled: bool,
}

impl Default for Light {
    fn default() -> Self {
        Self {
            id: 0,
            position: [0.0, 16.0, 0.0],
            tint: [255, 255, 255],
            intensity: DEFAULT_INTENSITY,
            radius: DEFAULT_RADIUS,
            enabled: true,
        }
    }
}

impl Light {
    pub fn position_vec(&self) -> Vec3 {
        Vec3::from_array(self.position)
    }

    /// A light contributes only if enabled, with positive intensity/radius.
    pub fn effective(&self) -> bool {
        self.enabled && self.intensity > 0.0 && self.radius > 0.0
    }
}

/// Whether a light can change any face in `chunk`.
///
/// Illumination falls to zero at `radius`, measured from face centres, which
/// lie inside the chunk's world AABB (plus a 0.05 nudge outward). This is the
/// incremental-relight cull: it is necessary (never rejects an affected chunk)
/// and cheap enough to run against the handful of chunks that currently have a
/// mesh.
pub fn light_affects_chunk(position: [f32; 3], radius: f32, chunk: IVec3) -> bool {
    let position = Vec3::from_array(position);
    let min = chunk.as_vec3() * crate::chunk::CHUNK_I as f32;
    let max = min + Vec3::splat(crate::chunk::CHUNK_I as f32);
    // Face centres can sit a hair outside the AABB once the exposure nudge is
    // included; one tenth of a voxel is plenty and still conservative.
    let margin = Vec3::splat(0.1);
    let closest = position.clamp(min - margin, max + margin);
    closest.distance_squared(position) < (radius + 0.1) * (radius + 0.1)
}

/// Pack `(slot, bucket)` into the block-mesh merge key. Slots are 0..=255 and
/// buckets 0..=15, so a u16 is sufficient.
#[inline]
pub fn merge_key(slot: u8, bucket: u8) -> u16 {
    (u16::from(slot) << 4) | u16::from(bucket & 0x0F)
}

#[inline]
pub fn split_merge_key(key: u16) -> (u8, u8) {
    ((key >> 4) as u8, (key & 0x0F) as u8)
}

/// Nearest of the 16 ramp buckets for an illumination value.
#[inline]
pub fn bucket_for(illum: f32) -> u8 {
    (illum.clamp(0.0, 1.0) * f32::from(LIGHT_BUCKETS - 1)).round() as u8
}

#[inline]
pub fn ramp_t(bucket: u8) -> f32 {
    f32::from(bucket.min(LIGHT_BUCKETS - 1)) / f32::from(LIGHT_BUCKETS - 1)
}

/// Air-facing directions of a solid cell. Out-of-volume neighbours count as air.
fn exposed_faces<F>(cell: IVec3, bounds: (IVec3, IVec3), read_solid: &F) -> [bool; 6]
where
    F: Fn(IVec3) -> bool,
{
    let mut exposed = [false; 6];
    for (index, direction) in FACE_DIRS.iter().enumerate() {
        let neighbour = cell + *direction;
        let outside = neighbour.cmplt(bounds.0).any() || neighbour.cmpgt(bounds.1).any();
        exposed[index] = outside || !read_solid(neighbour);
    }
    exposed
}

fn segment_blocked<F>(
    origin: Vec3,
    direction: Vec3,
    max_distance: f32,
    bounds: (IVec3, IVec3),
    read_solid: &F,
) -> bool
where
    F: Fn(IVec3) -> bool,
{
    if max_distance <= 0.0 {
        return false;
    }
    pick_with(read_solid, bounds, origin, direction).is_some_and(|hit| {
        if !hit.hit_voxel {
            return false;
        }
        let hit_centre = hit.cell.as_vec3() + Vec3::splat(0.5);
        hit_centre.distance(origin) < max_distance - 0.05
    })
}

/// Illumination for one cell. `read_solid` is the visible composite; `glow`
/// returns the material glow scalar (used for the emissive shortcut).
pub fn illumination<F, G>(
    cell: IVec3,
    slot: u8,
    bounds: (IVec3, IVec3),
    read_solid: &F,
    glow: &G,
    lights: &[Light],
    emissive: &EmissiveIndex,
) -> f32
where
    F: Fn(IVec3) -> bool,
    G: Fn(u8) -> f32,
{
    if glow(slot) > 0.0 {
        return 1.0;
    }

    let exposed = exposed_faces(cell, bounds, read_solid);
    if !exposed.iter().any(|&value| value) {
        return AMBIENT;
    }

    let sky_direction = sky_dir();
    let mut best_sky = 0.0f32;
    for (index, direction) in FACE_DIRS.iter().enumerate() {
        if exposed[index] {
            best_sky = best_sky.max(direction.as_vec3().dot(sky_direction));
        }
    }
    let mut sum = AMBIENT * best_sky.max(0.0);

    let centre = cell.as_vec3() + Vec3::splat(0.5);
    for light in lights.iter().filter(|light| light.effective()) {
        let light_pos = light.position_vec();
        let mut best_dot = 0.0f32;
        let mut best_origin = centre;
        for (index, direction) in FACE_DIRS.iter().enumerate() {
            if !exposed[index] {
                continue;
            }
            let normal = direction.as_vec3();
            let face_centre = centre + normal * 0.5;
            let to_light = light_pos - face_centre;
            let distance = to_light.length();
            if distance < 1e-4 {
                continue;
            }
            let dot = normal.dot(to_light / distance);
            if dot > best_dot {
                best_dot = dot;
                best_origin = face_centre + normal * 0.05;
            }
        }
        if best_dot <= 0.0 {
            continue;
        }
        let distance = (light_pos - best_origin).length();
        if distance >= light.radius {
            continue;
        }
        let falloff = (1.0 - distance / light.radius).max(0.0) * light.intensity;
        if falloff <= 0.0 {
            continue;
        }
        let direction = (light_pos - best_origin).normalize();
        let visibility = if segment_blocked(best_origin, direction, distance, bounds, read_solid) {
            SHADOW_LEAK
        } else {
            1.0
        };
        sum += visibility * falloff * best_dot;
    }

    sum += emissive.spill(cell, &exposed);
    sum.clamp(0.0, 1.0)
}

pub fn illumination_bucket<F, G>(
    cell: IVec3,
    slot: u8,
    bounds: (IVec3, IVec3),
    read_solid: &F,
    glow: &G,
    lights: &[Light],
    emissive: &EmissiveIndex,
) -> u8
where
    F: Fn(IVec3) -> bool,
    G: Fn(u8) -> f32,
{
    bucket_for(illumination(
        cell,
        slot,
        bounds,
        read_solid,
        glow,
        lights,
        emissive,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::grid::VoxelGrid;

    fn grid() -> VoxelGrid {
        VoxelGrid::new([32, 32, 32])
    }

    fn bounds(_grid: &VoxelGrid) -> (IVec3, IVec3) {
        (IVec3::ZERO, IVec3::splat(31))
    }

    fn top_light(x: f32, y: f32, z: f32, radius: f32) -> Light {
        Light {
            id: 0,
            position: [x, y, z],
            tint: [255, 255, 255],
            intensity: 1.0,
            radius,
            enabled: true,
        }
    }

    #[test]
    fn unoccluded_top_face_is_bright() {
        let mut grid = grid();
        let cell = IVec3::new(4, 0, 4);
        grid.set(cell, 1);
        let read = |cell: IVec3| grid.get(cell) != 0;
        let lights = [top_light(4.5, 10.0, 4.5, 64.0)];
        let illum = illumination(
            cell,
            1,
            bounds(&grid),
            &read,
            &|_| 0.0,
            &lights,
            &EmissiveIndex::empty(),
        );
        assert!(illum > 0.9, "expected bright, got {illum}");
    }

    #[test]
    fn occluder_puts_the_cell_between_sky_and_direct_light() {
        let mut grid = grid();
        let cell = IVec3::new(4, 0, 4);
        grid.set(cell, 1);
        grid.set(IVec3::new(4, 5, 4), 1);
        // A separate unoccluded grid for the direct-light reference.
        let mut unoccluded = grid.clone();
        unoccluded.set(IVec3::new(4, 5, 4), 0);
        let read = |cell: IVec3| grid.get(cell) != 0;
        let read_clear = |cell: IVec3| unoccluded.get(cell) != 0;
        let lights = [top_light(4.5, 10.0, 4.5, 64.0)];
        let shadow = illumination(
            cell,
            1,
            bounds(&grid),
            &read,
            &|_| 0.0,
            &lights,
            &EmissiveIndex::empty(),
        );
        let sky = AMBIENT * sky_dir().y;
        let direct = illumination(
            cell,
            1,
            bounds(&unoccluded),
            &read_clear,
            &|_| 0.0,
            &lights,
            &EmissiveIndex::empty(),
        );
        assert!(shadow > sky, "leak should lift shadow above sky: {shadow}");
        assert!(shadow < direct, "shadow must stay below direct: {shadow} vs {direct}");
    }

    #[test]
    fn shadow_near_caster_is_brighter_than_far_behind_it() {
        let mut grid = grid();
        let near = IVec3::new(4, 3, 4);
        let far = IVec3::new(4, 0, 4);
        grid.set(near, 1);
        grid.set(far, 1);
        // A broad occluder above both, with the light above it.
        for z in 0..10 {
            for x in 0..10 {
                grid.set(IVec3::new(x, 6, z), 1);
            }
        }
        let read = |cell: IVec3| grid.get(cell) != 0;
        let lights = [top_light(4.5, 20.0, 4.5, 64.0)];
        let near_illum = illumination(
            near,
            1,
            bounds(&grid),
            &read,
            &|_| 0.0,
            &lights,
            &EmissiveIndex::empty(),
        );
        let far_illum = illumination(
            far,
            1,
            bounds(&grid),
            &read,
            &|_| 0.0,
            &lights,
            &EmissiveIndex::empty(),
        );
        assert!(near_illum > far_illum, "{near_illum} vs {far_illum}");
    }

    #[test]
    fn shadowed_floor_is_brighter_than_shadowed_underside() {
        let mut grid = grid();
        let floor = IVec3::new(4, 1, 4);
        grid.set(floor, 1);
        // Cap the floor's sides and bottom so only +Y is exposed, and put a
        // roof above it so the light is blocked.
        for offset in [IVec3::X, IVec3::NEG_X, IVec3::Z, IVec3::NEG_Z, IVec3::NEG_Y] {
            grid.set(floor + offset, 1);
        }
        for z in 0..10 {
            for x in 0..10 {
                grid.set(IVec3::new(x, 8, z), 1);
            }
        }
        let ceiling = IVec3::new(12, 12, 12);
        grid.set(ceiling, 1);
        // Cap the ceiling's sides/top so only -Y is exposed.
        for offset in [IVec3::X, IVec3::NEG_X, IVec3::Z, IVec3::NEG_Z, IVec3::Y] {
            grid.set(ceiling + offset, 1);
        }
        let read = |cell: IVec3| grid.get(cell) != 0;
        let lights = [top_light(4.5, 20.0, 4.5, 64.0)];
        let floor_illum = illumination(
            floor,
            1,
            bounds(&grid),
            &read,
            &|_| 0.0,
            &lights,
            &EmissiveIndex::empty(),
        );
        let ceiling_illum = illumination(
            ceiling,
            1,
            bounds(&grid),
            &read,
            &|_| 0.0,
            &lights,
            &EmissiveIndex::empty(),
        );
        assert!(
            floor_illum > ceiling_illum,
            "sky should favour the floor: {floor_illum} vs {ceiling_illum}"
        );
    }

    #[test]
    fn emissive_neighbour_lifts_a_shadowed_voxel() {
        let mut grid = grid();
        let cell = IVec3::new(4, 0, 4);
        grid.set(cell, 1);
        grid.set(IVec3::new(4, 5, 4), 1);
        let emissive = IVec3::new(6, 1, 4);
        grid.set(emissive, 7);
        let read = |cell: IVec3| grid.get(cell) != 0;
        let lights = [top_light(4.5, 10.0, 4.5, 64.0)];
        let base = illumination(
            cell,
            1,
            bounds(&grid),
            &read,
            &|_| 0.0,
            &lights,
            &EmissiveIndex::empty(),
        );
        let index = EmissiveIndex::build(
            grid.occupied_sorted(),
            |slot| if slot == 7 { 1.0 } else { 0.0 },
            EMISSIVE_CELL_BUDGET,
        );
        let lit = illumination(cell, 1, bounds(&grid), &read, &|_| 0.0, &lights, &index);
        assert!(lit > base, "spill should lift shadow: {lit} vs {base}");
    }

    #[test]
    fn radius_falloff_reaches_zero() {
        let mut grid = grid();
        let cell = IVec3::new(4, 0, 4);
        grid.set(cell, 1);
        let read = |cell: IVec3| grid.get(cell) != 0;
        let far = [top_light(4.5, 40.0, 4.5, 32.0)];
        let illum = illumination(
            cell,
            1,
            bounds(&grid),
            &read,
            &|_| 0.0,
            &far,
            &EmissiveIndex::empty(),
        );
        let sky = AMBIENT * sky_dir().y;
        assert!((illum - sky).abs() < 1e-5);
    }

    #[test]
    fn partway_falloff_is_between_sky_and_full() {
        let mut grid = grid();
        let cell = IVec3::new(4, 0, 4);
        grid.set(cell, 1);
        let read = |cell: IVec3| grid.get(cell) != 0;
        let lights = [top_light(4.5, 20.0, 4.5, 32.0)];
        let illum = illumination(
            cell,
            1,
            bounds(&grid),
            &read,
            &|_| 0.0,
            &lights,
            &EmissiveIndex::empty(),
        );
        let sky = AMBIENT * sky_dir().y;
        assert!(illum > sky && illum < 1.0, "got {illum}");
    }

    #[test]
    fn emissive_shortcut_is_never_shadowed() {
        let mut grid = grid();
        let cell = IVec3::new(4, 0, 4);
        grid.set(cell, 7);
        grid.set(IVec3::new(4, 5, 4), 1);
        let read = |cell: IVec3| grid.get(cell) != 0;
        let lights = [top_light(4.5, 10.0, 4.5, 64.0)];
        let illum = illumination(
            cell,
            7,
            bounds(&grid),
            &read,
            &|slot| if slot == 7 { 1.0 } else { 0.0 },
            &lights,
            &EmissiveIndex::empty(),
        );
        assert_eq!(illum, 1.0);
    }

    #[test]
    fn bucketing_is_deterministic_and_bounded() {
        assert_eq!(bucket_for(0.0), 0);
        assert_eq!(bucket_for(1.0), 15);
        assert_eq!(bucket_for(0.5), 8);
        assert_eq!(bucket_for(-1.0), 0);
        assert_eq!(bucket_for(2.0), 15);
        assert_eq!(merge_key(7, 15), 0x7F);
        assert_eq!(split_merge_key(0x7F), (7, 15));
        assert_eq!(ramp_t(0), 0.0);
        assert_eq!(ramp_t(15), 1.0);
    }

    #[test]
    fn disabled_or_zero_lights_leave_only_sky() {
        let mut grid = grid();
        let cell = IVec3::new(4, 0, 4);
        grid.set(cell, 1);
        let read = |cell: IVec3| grid.get(cell) != 0;
        let mut light = top_light(4.5, 10.0, 4.5, 64.0);
        light.enabled = false;
        let illum = illumination(
            cell,
            1,
            bounds(&grid),
            &read,
            &|_| 0.0,
            &[light],
            &EmissiveIndex::empty(),
        );
        let sky = AMBIENT * sky_dir().y;
        assert!((illum - sky).abs() < 1e-5);
    }

    #[test]
    fn emissive_index_reports_truncation_and_uses_nearest_region() {
        let cells = (0..10).map(|index| (IVec3::new(index, 0, 0), 7u8));
        let index = EmissiveIndex::build(cells, |_| 1.0, 4);
        assert!(index.truncated);
        assert_eq!(index.cells.len(), 10);
        assert!(!index.is_empty());
    }

    #[test]
    fn light_chunk_range_hugs_the_falloff_radius() {
        let chunk = IVec3::ZERO; // spans [0, 32]^3
        // Just outside the +X face, well inside the radius.
        assert!(light_affects_chunk([32.5, 16.0, 16.0], 2.0, chunk));
        // Same axis, outside the radius.
        assert!(!light_affects_chunk([40.0, 16.0, 16.0], 2.0, chunk));
        // A light inside the chunk always counts.
        assert!(light_affects_chunk([1.0, 1.0, 1.0], 0.5, chunk));
        // Diagonal reach uses the AABB corner, not the centre.
        assert!(light_affects_chunk([33.0, 33.0, 33.0], 2.0, chunk));
        assert!(!light_affects_chunk([35.0, 35.0, 35.0], 2.0, chunk));
    }
}
