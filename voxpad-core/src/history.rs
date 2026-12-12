//! Stroke-based undo (ROADMAP §2.3, C4). One drag = one history entry made of
//! per-cell deltas. Branches clear redo. The cap is 200 entries, oldest
//! trimmed. Cost is O(cells touched), never O(volume).

use crate::grid::LayerStack;
use glam::IVec3;
use std::collections::HashMap;

pub const DEFAULT_CAP: usize = 200;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CellDelta {
    pub cell: IVec3,
    pub before: u8,
    pub after: u8,
}

#[derive(Clone, Debug, Default)]
pub struct Stroke {
    pub layer: usize,
    pub cells: Vec<CellDelta>,
    touched: HashMap<IVec3, usize>,
}

impl Stroke {
    pub fn len(&self) -> usize {
        self.cells.len()
    }

    pub fn is_empty(&self) -> bool {
        self.cells.is_empty()
    }

    pub fn before_at(&self, cell: IVec3) -> Option<u8> {
        self.touched.get(&cell).map(|&index| self.cells[index].before)
    }

    /// Bounds of every touched cell (inclusive), useful for previews.
    pub fn touched_bounds(&self) -> Option<(IVec3, IVec3)> {
        let mut iter = self.cells.iter().map(|delta| delta.cell);
        let first = iter.next()?;
        let mut min = first;
        let mut max = first;
        for cell in iter {
            min = min.min(cell);
            max = max.max(cell);
        }
        Some((min, max))
    }
}

#[derive(Clone, Debug)]
pub struct History {
    undo: Vec<Stroke>,
    redo: Vec<Stroke>,
    current: Option<Stroke>,
    cap: usize,
}

impl Default for History {
    fn default() -> Self {
        Self::new(DEFAULT_CAP)
    }
}

impl History {
    pub fn new(cap: usize) -> Self {
        Self {
            undo: Vec::new(),
            redo: Vec::new(),
            current: None,
            cap: cap.max(1),
        }
    }

    pub fn cap(&self) -> usize {
        self.cap
    }

    pub fn begin(&mut self, layer: usize) {
        // Starting a new interaction commits any dangling stroke first.
        self.end();
        self.current = Some(Stroke {
            layer,
            ..Stroke::default()
        });
    }

    pub fn is_open(&self) -> bool {
        self.current.is_some()
    }

    pub fn current_layer(&self) -> Option<usize> {
        self.current.as_ref().map(|stroke| stroke.layer)
    }

    /// Record one cell write in the open stroke. Deduplicates by cell: the
    /// first `before` is kept and `after` is updated. Returns whether the grid
    /// changed.
    pub fn record(&mut self, stack: &mut LayerStack, cell: IVec3, new_slot: u8) -> bool {
        let Some(stroke) = self.current.as_mut() else {
            return false;
        };
        let layer = stroke.layer;
        if layer >= stack.layers.len() {
            return false;
        }
        let grid = &mut stack.layers[layer].grid;
        if !grid.in_bounds(cell) {
            return false;
        }
        let before = grid.get(cell);
        if before == new_slot {
            return false;
        }

        if let Some(&index) = stroke.touched.get(&cell) {
            grid.set(cell, new_slot);
            stroke.cells[index].after = new_slot;
            return true;
        }

        if !grid.set(cell, new_slot) {
            return false;
        }
        stroke.touched.insert(cell, stroke.cells.len());
        stroke.cells.push(CellDelta {
            cell,
            before,
            after: new_slot,
        });
        true
    }

    /// Record against an explicit layer (used when a stroke must stay on the
    /// layer it began on, e.g. after the active layer changes mid-gesture).
    pub fn record_on(
        &mut self,
        stack: &mut LayerStack,
        layer: usize,
        cell: IVec3,
        new_slot: u8,
    ) -> bool {
        if self.current.as_ref().map(|stroke| stroke.layer) != Some(layer) {
            return false;
        }
        self.record(stack, cell, new_slot)
    }

    /// Pre-stroke value if the cell was touched in the open stroke. The picker
    /// uses this so voxels painted earlier in the same drag do not occlude the
    /// ray (runaway-stacking guard).
    pub fn pre_stroke_value(&self, layer: usize, cell: IVec3) -> Option<u8> {
        let stroke = self.current.as_ref()?;
        if stroke.layer != layer {
            return None;
        }
        stroke.before_at(cell)
    }

    pub fn current_len(&self) -> usize {
        self.current.as_ref().map_or(0, Stroke::len)
    }

    pub fn current_touched_bounds(&self) -> Option<(IVec3, IVec3)> {
        self.current.as_ref()?.touched_bounds()
    }

    /// Commit the open stroke. Empty/no-op strokes are discarded. Committing
    /// clears the redo branch.
    pub fn end(&mut self) {
        let Some(mut stroke) = self.current.take() else {
            return;
        };
        stroke.cells.retain(|delta| delta.before != delta.after);
        if stroke.cells.is_empty() {
            return;
        }
        stroke.touched.clear();
        self.undo.push(stroke);
        if self.undo.len() > self.cap {
            self.undo.remove(0);
        }
        self.redo.clear();
    }

    /// Roll the open stroke back to its pre-stroke state and discard it.
    pub fn abort(&mut self, stack: &mut LayerStack) {
        let Some(stroke) = self.current.take() else {
            return;
        };
        if let Some(layer) = stack.layers.get_mut(stroke.layer) {
            for delta in stroke.cells.iter().rev() {
                layer.grid.set(delta.cell, delta.before);
            }
        }
    }

    pub fn undo(&mut self, stack: &mut LayerStack) -> bool {
        let Some(stroke) = self.undo.pop() else {
            return false;
        };
        let Some(layer) = stack.layers.get_mut(stroke.layer) else {
            // Layer indices can shift on structural layer edits. Never consume
            // a stroke we cannot apply; the UI clears history at those
            // boundaries, but a stale entry must stay loud, not silently vanish.
            self.undo.push(stroke);
            return false;
        };
        for delta in stroke.cells.iter().rev() {
            layer.grid.set(delta.cell, delta.before);
        }
        self.redo.push(stroke);
        true
    }

    pub fn redo(&mut self, stack: &mut LayerStack) -> bool {
        let Some(stroke) = self.redo.pop() else {
            return false;
        };
        let Some(layer) = stack.layers.get_mut(stroke.layer) else {
            self.redo.push(stroke);
            return false;
        };
        for delta in &stroke.cells {
            layer.grid.set(delta.cell, delta.after);
        }
        self.undo.push(stroke);
        true
    }

    pub fn can_undo(&self) -> bool {
        !self.undo.is_empty()
    }

    pub fn can_redo(&self) -> bool {
        !self.redo.is_empty()
    }

    pub fn undo_len(&self) -> usize {
        self.undo.len()
    }

    pub fn redo_len(&self) -> usize {
        self.redo.len()
    }

    pub fn clear(&mut self) {
        self.undo.clear();
        self.redo.clear();
        self.current = None;
    }

    /// Layer indices shift when layers are removed/reordered; callers reset
    /// history at those boundaries. This helper is for tests and diagnostics.
    pub fn last_stroke(&self) -> Option<&Stroke> {
        self.undo.last()
    }

    pub fn top_undo_layer(&self) -> Option<usize> {
        self.undo.last().map(|stroke| stroke.layer)
    }

    pub fn top_redo_layer(&self) -> Option<usize> {
        self.redo.last().map(|stroke| stroke.layer)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn stack() -> LayerStack {
        LayerStack::new([64, 64, 64])
    }

    #[test]
    fn one_drag_is_one_history_entry() {
        let mut stack = stack();
        let mut history = History::default();
        history.begin(0);
        for x in 0..100 {
            history.record(&mut stack, IVec3::new(x % 64, x / 64, 0), 1);
        }
        history.end();
        assert_eq!(history.undo_len(), 1);
        assert_eq!(stack.layers[0].grid.count(), 100);
        assert_eq!(history.last_stroke().unwrap().len(), 100);
    }

    #[test]
    fn per_cell_dedup_keeps_original_before() {
        let mut stack = stack();
        let mut history = History::default();
        let cell = IVec3::new(1, 2, 3);
        history.begin(0);
        history.record(&mut stack, cell, 1);
        history.record(&mut stack, cell, 2);
        history.record(&mut stack, cell, 3);
        assert_eq!(history.current_len(), 1);
        history.end();
        assert_eq!(stack.layers[0].grid.get(cell), 3);
        history.undo(&mut stack);
        assert_eq!(stack.layers[0].grid.get(cell), 0);
        history.redo(&mut stack);
        assert_eq!(stack.layers[0].grid.get(cell), 3);
    }

    #[test]
    fn undo_redo_branching_clears_redo() {
        let mut stack = stack();
        let mut history = History::default();
        let cell = IVec3::new(0, 0, 0);
        history.begin(0);
        history.record(&mut stack, cell, 1);
        history.end();
        history.begin(0);
        history.record(&mut stack, cell, 2);
        history.end();
        assert_eq!(history.undo_len(), 2);

        history.undo(&mut stack);
        assert_eq!(stack.layers[0].grid.get(cell), 1);
        assert!(history.can_redo());

        history.begin(0);
        history.record(&mut stack, IVec3::new(1, 0, 0), 3);
        history.end();
        assert!(!history.can_redo(), "new work branches away from redo");
        history.undo(&mut stack);
        assert_eq!(stack.layers[0].grid.get(cell), 1);
    }

    #[test]
    fn cap_keeps_the_newest_entries() {
        let mut stack = stack();
        let mut history = History::new(200);
        for x in 0..205 {
            history.begin(0);
            history.record(&mut stack, IVec3::new(x % 64, x / 64, 0), 1);
            history.end();
        }
        assert_eq!(history.undo_len(), 200);
        for _ in 0..200 {
            assert!(history.undo(&mut stack));
        }
        assert!(!history.can_undo());
        // The five oldest strokes remain applied.
        assert_eq!(stack.layers[0].grid.count(), 5);
    }

    #[test]
    fn abort_rolls_back_open_stroke() {
        let mut stack = stack();
        let mut history = History::default();
        history.begin(0);
        history.record(&mut stack, IVec3::new(4, 0, 0), 2);
        history.abort(&mut stack);
        assert_eq!(stack.layers[0].grid.get(IVec3::new(4, 0, 0)), 0);
        assert_eq!(history.undo_len(), 0);
    }

    #[test]
    fn pre_stroke_visibility_hides_same_stroke_cells() {
        let mut stack = stack();
        let mut history = History::default();
        let cell = IVec3::new(5, 5, 5);
        history.begin(0);
        history.record(&mut stack, cell, 1);
        assert_eq!(history.pre_stroke_value(0, cell), Some(0));
        assert_eq!(history.pre_stroke_value(0, IVec3::ZERO), None);
        assert_eq!(history.pre_stroke_value(1, cell), None, "other layer untouched");
    }

    #[test]
    fn no_op_stroke_does_not_commit() {
        let mut stack = stack();
        let mut history = History::default();
        history.begin(0);
        history.record(&mut stack, IVec3::new(0, 0, 0), 0);
        history.end();
        assert_eq!(history.undo_len(), 0);
    }

    #[test]
    fn deltas_scale_with_touched_cells_not_volume() {
        let mut stack = stack();
        let mut history = History::default();
        history.begin(0);
        history.record(&mut stack, IVec3::new(10, 10, 10), 1);
        history.end();
        let stroke = history.last_stroke().unwrap();
        assert_eq!(stroke.len(), 1, "one delta for one touched cell");
        assert!(stroke.len() < 64 * 64 * 64 / 1000);
    }

    #[test]
    fn undo_can_span_layers_by_index() {
        let mut stack = stack();
        stack.add_layer("Upper");
        let mut history = History::default();
        history.begin(0);
        history.record(&mut stack, IVec3::new(0, 0, 0), 1);
        history.end();
        history.begin(1);
        history.record(&mut stack, IVec3::new(0, 0, 0), 2);
        history.end();
        history.undo(&mut stack);
        assert_eq!(stack.layers[1].grid.get(IVec3::ZERO), 0);
        assert_eq!(stack.layers[0].grid.get(IVec3::ZERO), 1);
        history.undo(&mut stack);
        assert_eq!(stack.layers[0].grid.get(IVec3::ZERO), 0);
    }

    #[test]
    fn undo_rejects_stroke_on_missing_layer_without_consuming_it() {
        let mut stack = stack();
        stack.add_layer("Upper");
        let mut history = History::default();
        history.begin(1);
        history.record(&mut stack, IVec3::new(2, 0, 0), 3);
        history.end();
        assert!(stack.remove_layer(1));
        let before = history.undo_len();
        assert!(!history.undo(&mut stack));
        assert_eq!(history.undo_len(), before);
        assert!(!history.can_redo());
    }
}
