//! One 32³ chunk. Slot 0 is air and is never a stored "painted" value; `count`
//! lets the grid drop the chunk the moment it empties.
//!
//! Flat index order matches the game's: `x + 32*(y + 32*z)`.

use glam::IVec3;

pub const CHUNK: usize = 32;
pub const CHUNK_I: i32 = CHUNK as i32;
pub const CHUNK_VOL: usize = CHUNK * CHUNK * CHUNK;

#[derive(Clone, Debug)]
pub struct Chunk {
    cells: Box<[u8; CHUNK_VOL]>,
    count: u32,
}

impl Chunk {
    pub fn new() -> Self {
        Self {
            cells: Box::new([0u8; CHUNK_VOL]),
            count: 0,
        }
    }

    #[inline]
    pub fn count(&self) -> u32 {
        self.count
    }

    #[inline]
    pub fn is_empty(&self) -> bool {
        self.count == 0
    }

    #[inline]
    pub fn get_local(&self, local: IVec3) -> u8 {
        self.cells[local_index(local)]
    }

    #[inline]
    pub fn set_local(&mut self, local: IVec3, slot: u8) -> u8 {
        let index = local_index(local);
        let previous = self.cells[index];
        if slot == 0 {
            if previous != 0 {
                self.count -= 1;
            }
        } else if previous == 0 {
            self.count += 1;
        }
        self.cells[index] = slot;
        previous
    }

    /// Raw 32³ slot bytes in the game's flat order. Exposed for the project
    /// format, which zstd-compresses exactly these bytes.
    pub fn as_bytes(&self) -> &[u8; CHUNK_VOL] {
        &self.cells
    }

    /// Replace the contents from raw slot bytes; recomputes occupancy.
    pub fn from_bytes(bytes: &[u8]) -> Self {
        assert_eq!(bytes.len(), CHUNK_VOL);
        let mut chunk = Self::new();
        chunk.cells.copy_from_slice(bytes);
        chunk.count = chunk.cells.iter().filter(|&&slot| slot != 0).count() as u32;
        chunk
    }
}

impl Default for Chunk {
    fn default() -> Self {
        Self::new()
    }
}

/// Chunk coordinate containing `cell`. `div_euclid` keeps negative axes sane,
/// even though the editor's working volume is non-negative.
#[inline]
pub fn chunk_coord(cell: IVec3) -> IVec3 {
    IVec3::new(
        cell.x.div_euclid(CHUNK_I),
        cell.y.div_euclid(CHUNK_I),
        cell.z.div_euclid(CHUNK_I),
    )
}

#[inline]
pub fn local_coord(cell: IVec3) -> IVec3 {
    IVec3::new(
        cell.x.rem_euclid(CHUNK_I),
        cell.y.rem_euclid(CHUNK_I),
        cell.z.rem_euclid(CHUNK_I),
    )
}

/// Flat index of a chunk-local coordinate: `x + 32*(y + 32*z)`.
#[inline]
pub fn local_index(local: IVec3) -> usize {
    local.x as usize + CHUNK * (local.y as usize + CHUNK * local.z as usize)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn flat_index_matches_game_order() {
        assert_eq!(local_index(IVec3::new(0, 0, 0)), 0);
        assert_eq!(local_index(IVec3::new(1, 0, 0)), 1);
        assert_eq!(local_index(IVec3::new(0, 1, 0)), 32);
        assert_eq!(local_index(IVec3::new(0, 0, 1)), 32 * 32);
        assert_eq!(local_index(IVec3::new(31, 31, 31)), CHUNK_VOL - 1);
    }

    #[test]
    fn occupancy_tracks_sets_and_clears() {
        let mut chunk = Chunk::new();
        chunk.set_local(IVec3::new(1, 2, 3), 7);
        assert_eq!(chunk.count(), 1);
        chunk.set_local(IVec3::new(1, 2, 3), 8);
        assert_eq!(chunk.count(), 1);
        chunk.set_local(IVec3::new(1, 2, 3), 0);
        assert_eq!(chunk.count(), 0);
        assert!(chunk.is_empty());
    }
}
