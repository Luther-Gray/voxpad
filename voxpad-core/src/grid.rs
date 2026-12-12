//! Sparse voxel grid (ROADMAP §2.2) and the layer stack.
//!
//! `VoxelGrid` is the roxel pattern: a `HashMap<IVec3, Chunk>` of 32³ chunks,
//! drop-on-empty, dirty-set remeshing with seam-aware neighbours. It is bounded
//! to a working volume whose dimensions are one of 32 / 64 / 128 / 256 / 512.

use crate::chunk::{chunk_coord, local_coord, Chunk, CHUNK_I, CHUNK_VOL};
use glam::IVec3;
use std::collections::{HashMap, HashSet};

pub const DEFAULT_DIMS: [u16; 3] = [64, 64, 64];
pub const ALLOWED_DIMS: [u16; 5] = [32, 64, 128, 256, 512];
/// Upper bound on saved layers; keeps the `LAYR` u16 count and the in-memory
/// stack bounded when a malformed project asks for thousands of layers.
pub const LAYER_MAX: usize = 256;

pub fn valid_dims(dims: [u16; 3]) -> bool {
    dims.iter()
        .all(|&axis| ALLOWED_DIMS.contains(&axis))
}

#[derive(Clone, Debug)]
pub struct VoxelGrid {
    chunks: HashMap<IVec3, Chunk>,
    dirty: HashSet<IVec3>,
    count: usize,
    dims: [u16; 3],
}

impl VoxelGrid {
    pub fn new(dims: [u16; 3]) -> Self {
        assert!(valid_dims(dims), "working volume must be 32..=512 chunk-aligned");
        Self {
            chunks: HashMap::new(),
            dirty: HashSet::new(),
            count: 0,
            dims,
        }
    }

    pub fn default_sized() -> Self {
        Self::new(DEFAULT_DIMS)
    }

    pub fn dims(&self) -> [u16; 3] {
        self.dims
    }

    #[inline]
    pub fn in_bounds(&self, cell: IVec3) -> bool {
        cell.x >= 0
            && cell.y >= 0
            && cell.z >= 0
            && (cell.x as u32) < self.dims[0] as u32
            && (cell.y as u32) < self.dims[1] as u32
            && (cell.z as u32) < self.dims[2] as u32
    }

    #[inline]
    pub fn chunk_in_bounds(&self, coord: IVec3) -> bool {
        coord.x >= 0
            && coord.y >= 0
            && coord.z >= 0
            && (coord.x as u32) < self.dims[0] as u32 / CHUNK_I as u32
            && (coord.y as u32) < self.dims[1] as u32 / CHUNK_I as u32
            && (coord.z as u32) < self.dims[2] as u32 / CHUNK_I as u32
    }

    /// Slot at `cell`; 0 means air (also returned outside the volume).
    #[inline]
    pub fn get(&self, cell: IVec3) -> u8 {
        let coord = chunk_coord(cell);
        self.chunks
            .get(&coord)
            .map(|chunk| chunk.get_local(local_coord(cell)))
            .unwrap_or(0)
    }

    /// Write a slot. Returns `false` when `cell` is outside the working
    /// volume. Writing air to an already-empty cell is a no-op.
    pub fn set(&mut self, cell: IVec3, slot: u8) -> bool {
        if !self.in_bounds(cell) {
            return false;
        }
        let coord = chunk_coord(cell);
        let local = local_coord(cell);

        if slot == 0 {
            let Some(chunk) = self.chunks.get_mut(&coord) else {
                return true;
            };
            let previous = chunk.get_local(local);
            if previous == 0 {
                return true;
            }
            chunk.set_local(local, 0);
            self.count -= 1;
            if chunk.is_empty() {
                self.chunks.remove(&coord);
                self.mark_chunk_gone(coord);
            } else {
                self.mark_cell_dirty(cell);
            }
            return true;
        }

        let was_present = self
            .chunks
            .get(&coord)
            .is_some_and(|chunk| chunk.get_local(local) != 0);
        let chunk = self
            .chunks
            .entry(coord)
            .or_default();
        let previous = chunk.set_local(local, slot);
        if previous == 0 && !was_present {
            self.count += 1;
        }
        if previous != slot {
            self.mark_cell_dirty(cell);
        }
        true
    }

    /// Seam-aware dirty marking (ROXEL pattern): a cell on a chunk face also
    /// dirties the chunk on the other side of the seam.
    pub fn mark_cell_dirty(&mut self, cell: IVec3) {
        let coord = chunk_coord(cell);
        let local = local_coord(cell);
        self.insert_dirty(coord);
        if local.x == 0 {
            self.insert_dirty(coord - IVec3::X);
        }
        if local.x == CHUNK_I - 1 {
            self.insert_dirty(coord + IVec3::X);
        }
        if local.y == 0 {
            self.insert_dirty(coord - IVec3::Y);
        }
        if local.y == CHUNK_I - 1 {
            self.insert_dirty(coord + IVec3::Y);
        }
        if local.z == 0 {
            self.insert_dirty(coord - IVec3::Z);
        }
        if local.z == CHUNK_I - 1 {
            self.insert_dirty(coord + IVec3::Z);
        }
    }

    #[inline]
    fn insert_dirty(&mut self, coord: IVec3) {
        if self.chunk_in_bounds(coord) {
            self.dirty.insert(coord);
        }
    }

    fn mark_chunk_gone(&mut self, coord: IVec3) {
        self.insert_dirty(coord);
        for axis in [IVec3::X, IVec3::Y, IVec3::Z] {
            self.insert_dirty(coord - axis);
            self.insert_dirty(coord + axis);
        }
    }

    pub fn mark_chunk_dirty(&mut self, coord: IVec3) {
        self.insert_dirty(coord);
        for axis in [IVec3::X, IVec3::Y, IVec3::Z] {
            self.insert_dirty(coord - axis);
            self.insert_dirty(coord + axis);
        }
    }

    pub fn dirty_len(&self) -> usize {
        self.dirty.len()
    }

    pub fn is_dirty(&self) -> bool {
        !self.dirty.is_empty()
    }

    /// Drain up to `max` dirty chunk coordinates in deterministic (z, y, x)
    /// order. Remaining coords stay queued for later frames.
    pub fn take_dirty(&mut self, max: usize) -> Vec<IVec3> {
        if self.dirty.is_empty() || max == 0 {
            return Vec::new();
        }
        let mut all: Vec<IVec3> = self.dirty.drain().collect();
        all.sort_by_key(|coord| (coord.z, coord.y, coord.x));
        if all.len() > max {
            self.dirty.extend(all.split_off(max));
        }
        all
    }

    pub fn take_all_dirty(&mut self) -> Vec<IVec3> {
        self.take_dirty(usize::MAX)
    }

    pub fn count(&self) -> usize {
        self.count
    }

    pub fn is_empty(&self) -> bool {
        self.count == 0
    }

    pub fn clear(&mut self) {
        for coord in self.chunks.keys().copied().collect::<Vec<_>>() {
            self.mark_chunk_gone(coord);
        }
        self.chunks.clear();
        self.count = 0;
    }

    /// Only chunks with occupancy are present by invariant.
    pub fn chunk_keys_sorted(&self) -> Vec<IVec3> {
        let mut keys: Vec<IVec3> = self.chunks.keys().copied().collect();
        keys.sort_by_key(|coord| (coord.z, coord.y, coord.x));
        keys
    }

    pub fn chunk_count(&self) -> usize {
        self.chunks.len()
    }

    pub fn chunk_has_any(&self, coord: IVec3) -> bool {
        self.chunks.get(&coord).is_some_and(|chunk| !chunk.is_empty())
    }

    pub fn chunk(&self, coord: IVec3) -> Option<&Chunk> {
        self.chunks.get(&coord)
    }

    pub fn chunk_mut(&mut self, coord: IVec3) -> Option<&mut Chunk> {
        self.chunks.get_mut(&coord)
    }

    /// Insert a pre-decoded 32³ chunk. Used only by the project loader after
    /// saved slots have been remapped to the current palette. Empty chunks are
    /// dropped (never stored).
    pub fn insert_raw_chunk(&mut self, coord: IVec3, bytes: &[u8]) -> Result<(), String> {
        if !self.chunk_in_bounds(coord) {
            return Err(format!("chunk coord {coord:?} is outside the working volume"));
        }
        if bytes.len() != CHUNK_VOL {
            return Err(format!(
                "chunk {coord:?} payload is {} bytes, expected {CHUNK_VOL}",
                bytes.len()
            ));
        }
        let chunk = Chunk::from_bytes(bytes);
        if chunk.is_empty() {
            return Ok(());
        }
        if self.chunks.contains_key(&coord) {
            return Err(format!("duplicate chunk coord {coord:?}"));
        }
        self.count += chunk.count() as usize;
        self.chunks.insert(coord, chunk);
        self.mark_chunk_dirty(coord);
        Ok(())
    }

    /// Tight extents of painted voxels (inclusive), or `None` for an empty grid.
    pub fn tight_bounds(&self) -> Option<(IVec3, IVec3)> {
        let mut min = IVec3::splat(i32::MAX);
        let mut max = IVec3::splat(i32::MIN);
        let mut any = false;
        for (coord, chunk) in &self.chunks {
            if chunk.is_empty() {
                continue;
            }
            any = true;
            for z in 0..CHUNK_I {
                for y in 0..CHUNK_I {
                    for x in 0..CHUNK_I {
                        let local = IVec3::new(x, y, z);
                        if chunk.get_local(local) != 0 {
                            let world = coord * CHUNK_I + local;
                            min = min.min(world);
                            max = max.max(world);
                        }
                    }
                }
            }
        }
        any.then_some((min, max))
    }

    /// Occupied cells sorted by (z, y, x) for deterministic exports.
    pub fn occupied_sorted(&self) -> Vec<(IVec3, u8)> {
        let mut cells = Vec::with_capacity(self.count);
        for coord in self.chunk_keys_sorted() {
            let chunk = &self.chunks[&coord];
            for z in 0..CHUNK_I {
                for y in 0..CHUNK_I {
                    for x in 0..CHUNK_I {
                        let local = IVec3::new(x, y, z);
                        let slot = chunk.get_local(local);
                        if slot != 0 {
                            cells.push((coord * CHUNK_I + local, slot));
                        }
                    }
                }
            }
        }
        cells.sort_by_key(|(cell, _)| (cell.z, cell.y, cell.x));
        cells
    }

    /// Deterministic raw chunk list `(coord, 32³ bytes)` for the project writer.
    pub fn raw_chunks_sorted(&self) -> Vec<(IVec3, &[u8; CHUNK_VOL])> {
        self.chunk_keys_sorted()
            .into_iter()
            .filter_map(|coord| self.chunks.get(&coord).map(|chunk| (coord, chunk.as_bytes())))
            .collect()
    }

    /// Read a raw chunk's slot bytes (for meshing/debug).
    pub fn chunk_bytes(&self, coord: IVec3) -> Option<&[u8; CHUNK_VOL]> {
        self.chunks.get(&coord).map(|chunk| chunk.as_bytes())
    }
}

/// One named layer. The stack owns the grids so undo can address a layer by
/// index without borrowing metadata.
#[derive(Clone, Debug)]
pub struct Layer {
    pub name: String,
    pub visible: bool,
    pub grid: VoxelGrid,
}

impl Layer {
    pub fn new(name: impl Into<String>, dims: [u16; 3]) -> Self {
        Self {
            name: name.into(),
            visible: true,
            grid: VoxelGrid::new(dims),
        }
    }
}

/// Ordered bottom → top. Composite rule (pinned): per cell, the topmost
/// visible non-empty layer wins.
#[derive(Clone, Debug)]
pub struct LayerStack {
    pub layers: Vec<Layer>,
    pub active: usize,
    dims: [u16; 3],
}

impl LayerStack {
    pub fn new(dims: [u16; 3]) -> Self {
        Self {
            layers: vec![Layer::new("Layer 1", dims)],
            active: 0,
            dims,
        }
    }

    pub fn default_sized() -> Self {
        Self::new(DEFAULT_DIMS)
    }

    pub fn from_layers(dims: [u16; 3], layers: Vec<Layer>, active: usize) -> Self {
        assert!(!layers.is_empty(), "a project has at least one layer");
        let active = active.min(layers.len() - 1);
        Self {
            layers,
            active,
            dims,
        }
    }

    pub fn dims(&self) -> [u16; 3] {
        self.dims
    }

    pub fn active_index(&self) -> usize {
        self.active.min(self.layers.len().saturating_sub(1))
    }

    pub fn active_layer(&self) -> &Layer {
        &self.layers[self.active_index()]
    }

    pub fn active_layer_mut(&mut self) -> &mut Layer {
        let index = self.active_index();
        &mut self.layers[index]
    }

    pub fn active_grid(&self) -> &VoxelGrid {
        &self.active_layer().grid
    }

    pub fn active_grid_mut(&mut self) -> &mut VoxelGrid {
        let index = self.active_index();
        &mut self.layers[index].grid
    }

    /// Topmost visible non-empty slot at a world cell.
    pub fn slot_at(&self, cell: IVec3) -> u8 {
        for layer in self.layers.iter().rev() {
            if !layer.visible {
                continue;
            }
            let slot = layer.grid.get(cell);
            if slot != 0 {
                return slot;
            }
        }
        0
    }

    /// Flatten the visible layers into a fresh grid (export/selection source).
    pub fn composite(&self) -> VoxelGrid {
        let mut out = VoxelGrid::new(self.dims);
        for layer in &self.layers {
            if !layer.visible {
                continue;
            }
            for (cell, slot) in layer.grid.occupied_sorted() {
                out.set(cell, slot);
            }
        }
        out
    }

    pub fn any_visible_chunk(&self, coord: IVec3) -> bool {
        self.layers
            .iter()
            .any(|layer| layer.visible && layer.grid.chunk_has_any(coord))
    }

    /// Drain the dirty sets of every layer (visible or not); the renderer can
    /// decide what to rebuild.
    pub fn take_all_dirty(&mut self) -> Vec<IVec3> {
        let mut dirty = Vec::new();
        for layer in &mut self.layers {
            dirty.extend(layer.grid.take_all_dirty());
        }
        dirty.sort_by_key(|coord| (coord.z, coord.y, coord.x));
        dirty.dedup();
        dirty
    }

    pub fn add_layer(&mut self, name: impl Into<String>) -> usize {
        let index = self.layers.len();
        self.layers.push(Layer::new(name, self.dims));
        self.active = index;
        index
    }

    pub fn remove_layer(&mut self, index: usize) -> bool {
        if self.layers.len() <= 1 || index >= self.layers.len() {
            return false;
        }
        self.layers.remove(index);
        if self.active >= self.layers.len() {
            self.active = self.layers.len() - 1;
        }
        true
    }

    pub fn move_layer(&mut self, index: usize, delta: isize) -> bool {
        let target = index as isize + delta;
        if index >= self.layers.len() || target < 0 || target as usize >= self.layers.len() {
            return false;
        }
        let target = target as usize;
        self.layers.swap(index, target);
        if self.active == index {
            self.active = target;
        } else if self.active == target {
            self.active = index;
        }
        true
    }

    /// Merge `index` down into `index - 1`, preserving the upper layer where it
    /// paints (the same topmost-wins rule as compositing).
    pub fn merge_down(&mut self, index: usize) -> bool {
        if index == 0 || index >= self.layers.len() {
            return false;
        }
        let upper = self.layers[index].clone();
        let lower = &mut self.layers[index - 1];
        for (cell, slot) in upper.grid.occupied_sorted() {
            lower.grid.set(cell, slot);
        }
        self.layers.remove(index);
        if self.active >= self.layers.len() {
            self.active = self.layers.len() - 1;
        }
        true
    }

    /// Allocate a layer name that is not already used ("Layer 2", …).
    pub fn next_layer_name(&self) -> String {
        for n in 1..=100_000 {
            let candidate = format!("Layer {n}");
            if !self.layers.iter().any(|layer| layer.name == candidate) {
                return candidate;
            }
        }
        "Layer".to_owned()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn set_get_drop_and_count() {
        let mut grid = VoxelGrid::new([64, 64, 64]);
        let cell = IVec3::new(3, 4, 5);
        assert_eq!(grid.get(cell), 0);
        assert!(grid.set(cell, 7));
        assert_eq!(grid.get(cell), 7);
        assert_eq!(grid.count(), 1);
        assert_eq!(grid.chunk_count(), 1);
        assert!(grid.set(cell, 0));
        assert_eq!(grid.count(), 0);
        assert_eq!(grid.chunk_count(), 0, "empty chunks drop");
    }

    #[test]
    fn out_of_bounds_writes_are_refused() {
        let mut grid = VoxelGrid::new([32, 32, 32]);
        assert!(!grid.set(IVec3::new(-1, 0, 0), 1));
        assert!(!grid.set(IVec3::new(32, 0, 0), 1));
        assert!(!grid.set(IVec3::new(0, 0, 32), 1));
        assert_eq!(grid.count(), 0);
    }

    #[test]
    fn seam_writes_dirty_the_neighbour_chunk() {
        let mut grid = VoxelGrid::new([64, 64, 64]);
        grid.set(IVec3::new(31, 0, 0), 1);
        let dirty = grid.take_all_dirty();
        assert!(dirty.contains(&IVec3::new(0, 0, 0)));
        assert!(dirty.contains(&IVec3::new(1, 0, 0)));
    }

    #[test]
    fn tight_bounds_are_the_painted_extent() {
        let mut grid = VoxelGrid::new([64, 64, 64]);
        assert_eq!(grid.tight_bounds(), None);
        grid.set(IVec3::new(30, 0, 40), 1);
        grid.set(IVec3::new(33, 2, 41), 2);
        assert_eq!(
            grid.tight_bounds(),
            Some((IVec3::new(30, 0, 40), IVec3::new(33, 2, 41)))
        );
    }

    #[test]
    fn dirty_drain_is_capped_and_sorted() {
        let mut grid = VoxelGrid::new([128, 32, 32]);
        for x in 0..4 {
            grid.set(IVec3::new(x * 32 + 1, 0, 0), 1);
        }
        let first = grid.take_dirty(2);
        assert_eq!(first.len(), 2);
        let mut sorted = first.clone();
        sorted.sort_by_key(|c| (c.z, c.y, c.x));
        assert_eq!(first, sorted);
        assert_eq!(grid.take_dirty(2).len(), 2);
        assert!(!grid.is_dirty(), "leftover: {:?}", grid.take_all_dirty());
    }

    #[test]
    fn composite_topmost_visible_wins() {
        let mut stack = LayerStack::new([32, 32, 32]);
        let cell = IVec3::new(1, 1, 1);
        stack.layers[0].grid.set(cell, 1);
        stack.add_layer("Upper");
        stack.layers[1].grid.set(cell, 2);
        let composite = stack.composite();
        assert_eq!(composite.get(cell), 2, "top layer wins");
        stack.layers[1].visible = false;
        assert_eq!(stack.composite().get(cell), 1, "hidden layer is skipped");
        assert_eq!(stack.slot_at(cell), 1);
    }

    #[test]
    fn merge_down_preserves_upper_and_removes_layer() {
        let mut stack = LayerStack::new([32, 32, 32]);
        stack.layers[0].grid.set(IVec3::new(1, 0, 0), 1);
        stack.layers[0].grid.set(IVec3::new(2, 0, 0), 1);
        stack.add_layer("Upper");
        stack.layers[1].grid.set(IVec3::new(2, 0, 0), 2);
        assert!(stack.merge_down(1));
        assert_eq!(stack.layers.len(), 1);
        assert_eq!(stack.layers[0].grid.get(IVec3::new(1, 0, 0)), 1);
        assert_eq!(stack.layers[0].grid.get(IVec3::new(2, 0, 0)), 2);
    }

    #[test]
    fn cannot_remove_last_layer() {
        let mut stack = LayerStack::new([32, 32, 32]);
        assert!(!stack.remove_layer(0));
        assert_eq!(stack.layers.len(), 1);
    }
}
