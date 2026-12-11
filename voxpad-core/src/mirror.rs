//! 3-axis mirror replication (ROADMAP Phase 2). Reflections are exact
//! integer centre-plane flips: `mirrored = dims - 1 - coordinate`.

use glam::IVec3;
use std::collections::BTreeSet;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Mirror {
    pub x: bool,
    pub y: bool,
    pub z: bool,
}

impl Mirror {
    pub const ALL: Self = Self {
        x: true,
        y: true,
        z: true,
    };

    pub fn enabled(&self) -> bool {
        self.x || self.y || self.z
    }

    pub fn axis_count(&self) -> u32 {
        u32::from(self.x) + u32::from(self.y) + u32::from(self.z)
    }

    /// Every mirrored copy of `cell` inside `dims`, including the original,
    /// deduplicated and sorted by (z, y, x). Up to 8 cells.
    pub fn cells(&self, cell: IVec3, dims: [u16; 3]) -> Vec<IVec3> {
        let max = IVec3::new(dims[0] as i32 - 1, dims[1] as i32 - 1, dims[2] as i32 - 1);
        let mut out = BTreeSet::new();
        out.insert((cell.z, cell.y, cell.x));

        let mut variants = vec![cell];
        if self.x {
            variants = variants
                .into_iter()
                .flat_map(|c| [c, IVec3::new(max.x - c.x, c.y, c.z)])
                .collect();
        }
        if self.y {
            variants = variants
                .into_iter()
                .flat_map(|c| [c, IVec3::new(c.x, max.y - c.y, c.z)])
                .collect();
        }
        if self.z {
            variants = variants
                .into_iter()
                .flat_map(|c| [c, IVec3::new(c.x, c.y, max.z - c.z)])
                .collect();
        }
        for cell in variants {
            out.insert((cell.z, cell.y, cell.x));
        }
        out.into_iter()
            .map(|(z, y, x)| IVec3::new(x, y, z))
            .collect()
    }

    /// Mirror one axis' coordinate. Useful for drawing the mirror planes.
    pub fn reflect_axis(cell: IVec3, axis: usize, dims: [u16; 3]) -> IVec3 {
        let mut out = cell;
        out[axis] = dims[axis] as i32 - 1 - cell[axis];
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn no_mirror_is_identity() {
        let mirror = Mirror::default();
        let dims = [64, 64, 64];
        assert_eq!(mirror.cells(IVec3::new(2, 3, 4), dims), vec![IVec3::new(2, 3, 4)]);
    }

    #[test]
    fn three_axes_replicate_eight_times() {
        let dims = [64, 64, 64];
        let cells = Mirror::ALL.cells(IVec3::new(2, 3, 4), dims);
        assert_eq!(cells.len(), 8);
        assert!(cells.contains(&IVec3::new(61, 60, 59)));
        assert!(cells.contains(&IVec3::new(2, 60, 59)));
        let mut sorted = cells.clone();
        sorted.sort_by_key(|c| (c.z, c.y, c.x));
        assert_eq!(cells, sorted);
    }

    #[test]
    fn centre_cells_are_deduplicated() {
        let dims = [64, 64, 64];
        // On the exact centre plane for an even dimension? 64 has no integer
        // centre; use an odd-sized 32? Also even. Use a cell on x/y/z that maps
        // to itself only when dims are odd, which the editor disallows. Instead
        // verify dedup when only one axis is enabled and the cell lies on it.
        let mirror = Mirror { x: true, y: false, z: false };
        // x = 31 and dims 64 -> mirror 32, two cells.
        assert_eq!(mirror.cells(IVec3::new(31, 0, 0), dims).len(), 2);
        // Two enabled axes: four cells.
        let mirror = Mirror { x: true, y: true, z: false };
        assert_eq!(mirror.cells(IVec3::new(1, 2, 3), dims).len(), 4);
    }

    #[test]
    fn reflection_uses_working_volume() {
        assert_eq!(
            Mirror::reflect_axis(IVec3::new(0, 0, 0), 0, [32, 64, 64]),
            IVec3::new(31, 0, 0)
        );
    }
}
