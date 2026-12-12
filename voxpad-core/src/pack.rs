//! Stamp pack format v1 (ROADMAP §3). This module *is* the interface to the
//! game, so the writer and reader both fail closed and report every offender
//! in one pass.
//!
//! Layout (all integers little-endian, strings u16 byte-length prefixed):
//!
//! ```text
//! 0  4  magic b"VXSP"
//! 4  2  u16 version = 1
//! 6  4  u32 stamp count N
//! 10 8  u64 FNV-1a-64 content hash (bytes 10..18 treated as zero)
//! 18 4  u32 name-table count M (1..=255)
//! 22 .. name table: M × { u16 len, UTF-8 }
//! .. .. N × stamp
//! ```

use crate::io_util::{ByteReader, ByteWriter, FormatError};
use crate::palette::Palette;
use std::collections::{BTreeMap, BTreeSet};
use std::ops::Range;

pub const MAGIC: [u8; 4] = *b"VXSP";
pub const VERSION: u16 = 1;
pub const HASH_RANGE: Range<usize> = 10..18;

pub const FLAG_ROTATABLE: u8 = 1 << 0;
pub const FLAG_REQUIRES_GROUND_SUPPORT: u8 = 1 << 1;
pub const FLAG_NO_COLLISION: u8 = 1 << 2;
pub const FLAG_RESERVED_MASK: u8 = 0b1111_1000;

/// A record supplied by the editor, referencing a palette slot. The writer
/// translates slots to pack name-table indices.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ExportRecord {
    pub cell: [u16; 3],
    pub material_slot: u8,
    pub normal: u8,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ExportStamp {
    pub name: String,
    pub bounds: [u16; 3],
    pub anchor: [u16; 3],
    pub flags: u8,
    pub records: Vec<ExportRecord>,
}

/// A record in the pack's local frame; `material` indexes the name table.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PackRecord {
    pub cell: [u16; 3],
    pub material: u8,
    pub normal: u8,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PackStamp {
    pub name: String,
    pub bounds: [u16; 3],
    pub anchor: [u16; 3],
    pub flags: u8,
    pub records: Vec<PackRecord>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StampPack {
    /// Sorted bytewise ascending, unique, non-empty.
    pub names: Vec<String>,
    pub stamps: Vec<PackStamp>,
}

impl StampPack {
    pub fn record_count(&self) -> usize {
        self.stamps.iter().map(|s| s.records.len()).sum()
    }
}

/// FNV-1a-64 over the whole file with the hash field zeroed.
pub fn content_hash(bytes: &[u8]) -> u64 {
    let mut hash = crate::io_util::FNV_OFFSET_BASIS;
    for (index, &byte) in bytes.iter().enumerate() {
        let byte = if HASH_RANGE.contains(&index) { 0 } else { byte };
        hash ^= u64::from(byte);
        hash = hash.wrapping_mul(crate::io_util::FNV_PRIME);
    }
    hash
}

#[inline]
fn sort_key(cell: [u16; 3]) -> (u16, u16, u16) {
    // (z, y, x) ascending, identical to the game's flat-index order.
    (cell[2], cell[1], cell[0])
}

/// Encode one stamp as a v1 pack (the v1 writer always emits N = 1).
pub fn encode_stamp(stamp: &ExportStamp, palette: &Palette) -> Result<Vec<u8>, FormatError> {
    let mut errors = FormatError::default();
    validate_export_stamp(stamp, palette, &mut errors);
    if !errors.is_empty() {
        return Err(errors);
    }

    // Names actually referenced, sorted bytewise.
    let mut ids: BTreeSet<Vec<u8>> = BTreeSet::new();
    for record in &stamp.records {
        let material = palette
            .material(record.material_slot)
            .expect("validated above");
        ids.insert(material.id.as_bytes().to_vec());
    }
    let names: Vec<String> = ids
        .into_iter()
        .map(|bytes| String::from_utf8(bytes).expect("palette ids are UTF-8"))
        .collect();
    debug_assert!((1..=255).contains(&names.len()));

    let mut slot_to_index: BTreeMap<u8, u8> = BTreeMap::new();
    for record in &stamp.records {
        let id = palette
            .material(record.material_slot)
            .expect("validated above")
            .id
            .as_bytes();
        let index = names
            .iter()
            .position(|name| name.as_bytes() == id)
            .expect("name table contains every referenced id") as u8;
        slot_to_index.insert(record.material_slot, index);
    }

    let mut records = stamp.records.clone();
    records.sort_by_key(|record| sort_key(record.cell));

    let mut body = ByteWriter::new();
    body.string_u16(&stamp.name)?;
    for axis in stamp.bounds {
        body.u16(axis);
    }
    for axis in stamp.anchor {
        body.u16(axis);
    }
    body.u8(stamp.flags);
    body.u32(records.len() as u32);
    for record in &records {
        body.u16(record.cell[0]);
        body.u16(record.cell[1]);
        body.u16(record.cell[2]);
        body.u8(slot_to_index[&record.material_slot]);
        // v1 writer contract: stored-normal authoring is deferred, so the
        // byte is always zero regardless of what a caller puts in the struct.
        body.u8(0);
    }

    let mut out = ByteWriter::new();
    out.raw(&MAGIC);
    out.u16(VERSION);
    out.u32(1); // N
    out.u64(0); // hash placeholder
    out.u32(names.len() as u32);
    for name in &names {
        out.string_u16(name)?;
    }
    out.raw(&body.finish());
    let mut bytes = out.finish();
    let hash = content_hash(&bytes);
    bytes[HASH_RANGE].copy_from_slice(&hash.to_le_bytes());
    Ok(bytes)
}

fn validate_export_stamp(stamp: &ExportStamp, palette: &Palette, errors: &mut FormatError) {
    if stamp.name.is_empty() {
        errors.push("stamp name is empty");
    }
    if stamp.flags & FLAG_RESERVED_MASK != 0 {
        errors.push(format!(
            "stamp {:?}: placement_flags 0x{:02x} sets reserved bits (only 0x07 is valid)",
            stamp.name, stamp.flags
        ));
    }
    if stamp.records.is_empty() {
        errors.push(format!(
            "stamp {:?} has zero voxel records; zero-voxel stamps are rejected",
            stamp.name
        ));
    }
    for (axis, name) in ["x", "y", "z"].iter().enumerate() {
        if stamp.bounds[axis] == 0 {
            errors.push(format!("stamp {:?}: bounds_{name} is zero", stamp.name));
        }
        if stamp.anchor[axis] >= stamp.bounds[axis].max(1) {
            errors.push(format!(
                "stamp {:?}: anchor_{name} {} is outside bounds {}",
                stamp.name, stamp.anchor[axis], stamp.bounds[axis]
            ));
        }
    }

    let mut bad_slots: BTreeMap<u8, usize> = BTreeMap::new();
    for record in &stamp.records {
        match palette.material(record.material_slot) {
            None => *bad_slots.entry(record.material_slot).or_default() += 1,
            Some(material) if material.identifier == 0 => {
                *bad_slots.entry(record.material_slot).or_default() += 1
            }
            Some(_) => {}
        }
    }
    for (slot, count) in bad_slots {
        if let Some(material) = palette.material(slot) {
            errors.push(format!(
                "stamp {:?}: {count} record(s) reference air slot {slot} ({:?}); air is never a record",
                stamp.name, material.id
            ));
        } else {
            errors.push(format!(
                "stamp {:?}: {count} record(s) reference unknown palette slot {slot}",
                stamp.name
            ));
        }
    }

    if stamp.records.is_empty() {
        return;
    }

    let mut min = [u16::MAX; 3];
    let mut max = [0u16; 3];
    let mut outside = 0usize;
    for record in &stamp.records {
        for axis in 0..3 {
            min[axis] = min[axis].min(record.cell[axis]);
            max[axis] = max[axis].max(record.cell[axis]);
        }
        if (0..3).any(|axis| record.cell[axis] >= stamp.bounds[axis]) {
            outside += 1;
        }
    }
    if outside > 0 {
        errors.push(format!(
            "stamp {:?}: {outside} record(s) lie outside declared bounds {:?}",
            stamp.name, stamp.bounds
        ));
    }
    for axis in 0..3 {
        let axis_name = ["x", "y", "z"][axis];
        let tight = max[axis] - min[axis] + 1;
        if min[axis] != 0 || tight != stamp.bounds[axis] {
            errors.push(format!(
                "stamp {:?}: bounds_{axis_name} = {} is not tight; records span {}..={} (tight size {tight})",
                stamp.name, stamp.bounds[axis], min[axis], max[axis]
            ));
        }
    }

    let mut sorted = stamp.records.clone();
    sorted.sort_by_key(|record| sort_key(record.cell));
    for window in sorted.windows(2) {
        if window[0].cell == window[1].cell {
            errors.push(format!(
                "stamp {:?}: duplicate record coordinate ({}, {}, {})",
                stamp.name, window[0].cell[0], window[0].cell[1], window[0].cell[2]
            ));
        }
    }
}

/// Decode and validate a pack against a palette. Checks structure, ordering,
/// tight bounds, hash and material-name resolution in one pass.
pub fn decode(bytes: &[u8], palette: &Palette) -> Result<StampPack, FormatError> {
    let mut errors = FormatError::default();
    let pack = decode_structural_inner(bytes, &mut errors);

    if let Some(pack) = &pack {
        for name in &pack.names {
            match palette.slot_of_id(name) {
                None => errors.push(format!(
                    "name-table material {name:?} does not resolve against the loaded palette"
                )),
                Some(slot) if palette.is_air_slot(slot) => errors.push(format!(
                    "name-table material {name:?} is the palette's air material"
                )),
                Some(_) => {}
            }
        }
    }

    match pack {
        Some(pack) => errors.into_result(pack),
        None => Err(errors),
    }
}

/// Structural decode without palette resolution. Still checks hash, magic,
/// version, ordering and all layout invariants.
pub fn decode_structural(bytes: &[u8]) -> Result<StampPack, FormatError> {
    let mut errors = FormatError::default();
    let pack = decode_structural_inner(bytes, &mut errors);
    match pack {
        Some(pack) => errors.into_result(pack),
        None => Err(errors),
    }
}

fn decode_structural_inner(bytes: &[u8], errors: &mut FormatError) -> Option<StampPack> {
    if bytes.len() < HASH_RANGE.end {
        errors.push(format!(
            "file too short: {} bytes, need at least {}",
            bytes.len(),
            HASH_RANGE.end
        ));
        return None;
    }
    if bytes[0..4] != MAGIC {
        errors.push(format!(
            "bad magic: expected {:?}, got {:?}",
            String::from_utf8_lossy(&MAGIC),
            String::from_utf8_lossy(&bytes[0..4])
        ));
        return None;
    }

    let stored_hash = u64::from_le_bytes(bytes[HASH_RANGE].try_into().unwrap());
    let computed_hash = content_hash(bytes);
    if stored_hash != computed_hash {
        errors.push(format!(
            "content hash mismatch: stored 0x{stored_hash:016x}, computed 0x{computed_hash:016x}"
        ));
    }

    let mut reader = ByteReader::new(bytes);
    let _ = reader.bytes(4); // magic, checked above
    let version = match reader.u16() {
        Ok(version) => version,
        Err(err) => {
            errors.merge(err);
            return None;
        }
    };
    if version != VERSION {
        errors.push(format!(
            "unsupported pack version {version}; this editor implements version {VERSION}"
        ));
        return None;
    }
    let stamp_count = match reader.u32() {
        Ok(count) => count,
        Err(err) => {
            errors.merge(err);
            return None;
        }
    };
    if stamp_count == 0 {
        errors.push("stamp count is zero; a pack must contain at least one stamp");
    }
    if stamp_count as usize > reader.remaining() / 19 + 1 {
        errors.push(format!(
            "stamp count {stamp_count} is implausible for {} remaining bytes",
            reader.remaining()
        ));
        return None;
    }
    let _stored = reader.u64();
    let name_count = match reader.u32() {
        Ok(count) => count,
        Err(err) => {
            errors.merge(err);
            return None;
        }
    };
    if !(1..=255).contains(&name_count) {
        errors.push(format!(
            "name-table count {name_count} is outside 1..=255"
        ));
    }
    if name_count as usize > reader.remaining() / 2 {
        errors.push(format!(
            "name-table count {name_count} is implausible for {} remaining bytes",
            reader.remaining()
        ));
        return None;
    }

    let mut names: Vec<String> = Vec::with_capacity(name_count as usize);
    for index in 0..name_count as usize {
        let name = match reader.string_u16() {
            Ok(name) => name,
            Err(err) => {
                errors.merge(err);
                return None;
            }
        };
        if name.is_empty() {
            errors.push(format!("name-table entry #{index} is empty"));
        }
        if let Some(previous) = names.last() {
            if previous.as_bytes() >= name.as_bytes() {
                if previous.as_bytes() == name.as_bytes() {
                    errors.push(format!("duplicate name-table entry {name:?}"));
                } else {
                    errors.push(format!(
                        "name table is not sorted: {previous:?} precedes {name:?}"
                    ));
                }
            }
        }
        names.push(name.to_owned());
    }

    let mut stamps: Vec<PackStamp> = Vec::new();
    let mut stamp_names: BTreeSet<Vec<u8>> = BTreeSet::new();
    for stamp_index in 0..stamp_count as usize {
        let name = match reader.string_u16() {
            Ok(name) => name,
            Err(err) => {
                errors.merge(err);
                return None;
            }
        };
        let mut bounds = [0u16; 3];
        let mut anchor = [0u16; 3];
        for axis in &mut bounds {
            match reader.u16() {
                Ok(value) => *axis = value,
                Err(err) => {
                    errors.merge(err);
                    return None;
                }
            }
        }
        for axis in &mut anchor {
            match reader.u16() {
                Ok(value) => *axis = value,
                Err(err) => {
                    errors.merge(err);
                    return None;
                }
            }
        }
        let flags = match reader.u8() {
            Ok(flags) => flags,
            Err(err) => {
                errors.merge(err);
                return None;
            }
        };
        let record_count = match reader.u32() {
            Ok(count) => count,
            Err(err) => {
                errors.merge(err);
                return None;
            }
        };
        if record_count as usize > reader.remaining() / 8 {
            errors.push(format!(
                "stamp #{stamp_index} declares {record_count} records but only {} bytes remain",
                reader.remaining()
            ));
            return None;
        }

        let mut records = Vec::with_capacity(record_count as usize);
        for record_index in 0..record_count as usize {
            let x = match reader.u16() {
                Ok(value) => value,
                Err(err) => {
                    errors.merge(err);
                    return None;
                }
            };
            let y = match reader.u16() {
                Ok(value) => value,
                Err(err) => {
                    errors.merge(err);
                    return None;
                }
            };
            let z = match reader.u16() {
                Ok(value) => value,
                Err(err) => {
                    errors.merge(err);
                    return None;
                }
            };
            let material = match reader.u8() {
                Ok(value) => value,
                Err(err) => {
                    errors.merge(err);
                    return None;
                }
            };
            let normal = match reader.u8() {
                Ok(value) => value,
                Err(err) => {
                    errors.merge(err);
                    return None;
                }
            };
            records.push(PackRecord {
                cell: [x, y, z],
                material,
                normal,
            });
            if material as usize >= name_count as usize {
                errors.push(format!(
                    "stamp {name:?} record #{record_index}: material index {material} is outside name table 0..{name_count}"
                ));
            }
        }

        if name.is_empty() {
            errors.push(format!("stamp #{stamp_index} has an empty name"));
        }
        if !stamp_names.insert(name.as_bytes().to_vec()) {
            errors.push(format!("duplicate stamp name {name:?}"));
        }
        if flags & FLAG_RESERVED_MASK != 0 {
            errors.push(format!(
                "stamp {name:?}: placement_flags 0x{flags:02x} sets reserved bits"
            ));
        }
        if record_count == 0 {
            errors.push(format!("stamp {name:?} has zero voxel records"));
        }
        for (axis, axis_name) in ["x", "y", "z"].iter().enumerate() {
            if bounds[axis] == 0 {
                errors.push(format!("stamp {name:?}: bounds_{axis_name} is zero"));
            }
            if anchor[axis] >= bounds[axis].max(1) {
                errors.push(format!(
                    "stamp {name:?}: anchor_{axis_name} {} is outside bounds {}",
                    anchor[axis], bounds[axis]
                ));
            }
        }

        // Record ordering and tight bounds.
        let mut previous: Option<[u16; 3]> = None;
        let mut out_of_bounds = 0usize;
        let mut min = [u16::MAX; 3];
        let mut max = [0u16; 3];
        for record in &records {
            if let Some(prev) = previous {
                let prev_key = sort_key(prev);
                let key = sort_key(record.cell);
                if key == prev_key {
                    errors.push(format!(
                        "stamp {name:?}: duplicate or repeated record coordinate ({}, {}, {})",
                        record.cell[0], record.cell[1], record.cell[2]
                    ));
                } else if key < prev_key {
                    errors.push(format!(
                        "stamp {name:?}: records not sorted by (z, y, x) at ({}, {}, {})",
                        record.cell[0], record.cell[1], record.cell[2]
                    ));
                }
            }
            previous = Some(record.cell);
            for axis in 0..3 {
                min[axis] = min[axis].min(record.cell[axis]);
                max[axis] = max[axis].max(record.cell[axis]);
            }
            if (0..3).any(|axis| record.cell[axis] >= bounds[axis]) {
                out_of_bounds += 1;
            }
        }
        if out_of_bounds > 0 {
            errors.push(format!(
                "stamp {name:?}: {out_of_bounds} record(s) lie outside declared bounds {bounds:?}"
            ));
        }
        if record_count > 0 {
            for axis in 0..3 {
                let axis_name = ["x", "y", "z"][axis];
                let tight = max[axis] - min[axis] + 1;
                if min[axis] != 0 || tight != bounds[axis] {
                    errors.push(format!(
                        "stamp {name:?}: bounds_{axis_name} = {} is not tight; records span {}..={}",
                        bounds[axis], min[axis], max[axis]
                    ));
                }
            }
        }

        stamps.push(PackStamp {
            name: name.to_owned(),
            bounds,
            anchor,
            flags,
            records,
        });
    }

    if !reader.eof() {
        errors.push(format!(
            "{} trailing byte(s) after the last stamp",
            reader.remaining()
        ));
    }

    Some(StampPack { names, stamps })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::palette::test_palette;

    /// Frozen by the golden-fixture test; changing it changes the pack contract.
    const GOLDEN_HASH: u64 = 0x23d3_17b7_4c06_8d58;

    fn golden_stamp() -> ExportStamp {
        ExportStamp {
            name: "TestRuin".to_owned(),
            bounds: [3, 2, 2],
            anchor: [1, 0, 0],
            flags: FLAG_ROTATABLE,
            records: vec![
                ExportRecord { cell: [0, 0, 0], material_slot: 1, normal: 0 },
                ExportRecord { cell: [1, 0, 0], material_slot: 1, normal: 0 },
                ExportRecord { cell: [0, 1, 0], material_slot: 1, normal: 0 },
                ExportRecord { cell: [0, 0, 1], material_slot: 2, normal: 0 },
                ExportRecord { cell: [1, 0, 1], material_slot: 1, normal: 0 },
                ExportRecord { cell: [2, 1, 1], material_slot: 2, normal: 0 },
            ],
        }
    }

    #[test]
    fn golden_fixture_round_trip_and_frozen_hash() {
        let palette = test_palette();
        let bytes = encode_stamp(&golden_stamp(), &palette).expect("encode");
        let hash = u64::from_le_bytes(bytes[HASH_RANGE].try_into().unwrap());
        // Computed by this implementation and frozen here as the v1 contract.
        assert_eq!(hash, GOLDEN_HASH, "pack golden hash changed");

        let pack = decode(&bytes, &palette).expect("decode");
        assert_eq!(pack.names, vec!["TestMoss".to_owned(), "TestStone".to_owned()]);
        assert_eq!(pack.stamps.len(), 1);
        let stamp = &pack.stamps[0];
        assert_eq!(stamp.name, "TestRuin");
        assert_eq!(stamp.bounds, [3, 2, 2]);
        assert_eq!(stamp.anchor, [1, 0, 0]);
        assert_eq!(stamp.flags, 0x01);
        assert_eq!(
            stamp.records,
            vec![
                PackRecord { cell: [0, 0, 0], material: 0, normal: 0 },
                PackRecord { cell: [1, 0, 0], material: 0, normal: 0 },
                PackRecord { cell: [0, 1, 0], material: 0, normal: 0 },
                PackRecord { cell: [0, 0, 1], material: 1, normal: 0 },
                PackRecord { cell: [1, 0, 1], material: 0, normal: 0 },
                PackRecord { cell: [2, 1, 1], material: 1, normal: 0 },
            ]
        );

        let reencoded = encode_stamp(&golden_stamp(), &palette).unwrap();
        assert_eq!(bytes, reencoded, "encode must be byte-identical");
        assert_eq!(bytes.len(), 118);
    }

    #[test]
    fn writer_force_zeroes_stored_normals() {
        let palette = test_palette();
        let mut stamp = golden_stamp();
        for record in &mut stamp.records {
            record.normal = 255;
        }
        let bytes = encode_stamp(&stamp, &palette).unwrap();
        let pack = decode(&bytes, &palette).unwrap();
        assert!(pack.stamps[0].records.iter().all(|record| record.normal == 0));
        // Ignoring the field must produce exactly the same file as zero input.
        let clean = encode_stamp(&golden_stamp(), &palette).unwrap();
        assert_eq!(bytes, clean);
    }

    #[test]
    fn decode_reencode_is_byte_identical() {
        let palette = test_palette();
        let bytes = encode_stamp(&golden_stamp(), &palette).unwrap();
        let pack = decode(&bytes, &palette).unwrap();
        // Rebuild an export stamp from the decoded one through name→slot.
        let stamp = &pack.stamps[0];
        let export = ExportStamp {
            name: stamp.name.clone(),
            bounds: stamp.bounds,
            anchor: stamp.anchor,
            flags: stamp.flags,
            records: stamp
                .records
                .iter()
                .map(|record| ExportRecord {
                    cell: record.cell,
                    material_slot: palette
                        .slot_of_id(&pack.names[record.material as usize])
                        .unwrap(),
                    normal: record.normal,
                })
                .collect(),
        };
        assert_eq!(encode_stamp(&export, &palette).unwrap(), bytes);
    }

    // --- malformed-pack helpers ------------------------------------------

    fn encode_raw(names: &[&str], stamps: &[PackStamp], hash: bool) -> Vec<u8> {
        let mut out = ByteWriter::new();
        out.raw(&MAGIC);
        out.u16(VERSION);
        out.u32(stamps.len() as u32);
        out.u64(0);
        out.u32(names.len() as u32);
        for name in names {
            out.string_u16(name).unwrap();
        }
        for stamp in stamps {
            out.string_u16(&stamp.name).unwrap();
            for axis in stamp.bounds {
                out.u16(axis);
            }
            for axis in stamp.anchor {
                out.u16(axis);
            }
            out.u8(stamp.flags);
            out.u32(stamp.records.len() as u32);
            for record in &stamp.records {
                out.u16(record.cell[0]);
                out.u16(record.cell[1]);
                out.u16(record.cell[2]);
                out.u8(record.material);
                out.u8(record.normal);
            }
        }
        let mut bytes = out.finish();
        if hash {
            let value = content_hash(&bytes);
            bytes[HASH_RANGE].copy_from_slice(&value.to_le_bytes());
        }
        bytes
    }

    fn tiny_stamp(name: &str) -> PackStamp {
        PackStamp {
            name: name.to_owned(),
            bounds: [1, 1, 1],
            anchor: [0, 0, 0],
            flags: 0,
            records: vec![PackRecord { cell: [0, 0, 0], material: 0, normal: 0 }],
        }
    }

    #[test]
    fn rejects_unknown_and_air_names_with_complete_list() {
        let palette = test_palette();
        let names = ["TestAir", "UnknownA", "UnknownB"];
        let bytes = encode_raw(&names, &[tiny_stamp("S")], true);
        let err = decode(&bytes, &palette).unwrap_err();
        let text = err.offenders.join("\n");
        assert!(text.contains("UnknownA"));
        assert!(text.contains("UnknownB"));
        assert!(text.contains("air material"));
    }

    #[test]
    fn rejects_untight_bounds_on_every_axis() {
        let palette = test_palette();
        let mut stamp = golden_stamp();
        stamp.bounds = [5, 4, 3];
        let err = encode_stamp(&stamp, &palette).unwrap_err();
        let text = err.offenders.join("\n");
        assert_eq!(text.matches("is not tight").count(), 3, "{text}");
    }

    #[test]
    fn rejects_every_out_of_bounds_anchor_axis() {
        let palette = test_palette();
        let mut stamp = golden_stamp();
        stamp.anchor = [3, 2, 2];
        let err = encode_stamp(&stamp, &palette).unwrap_err();
        let text = err.offenders.join("\n");
        assert_eq!(text.matches("is outside bounds").count(), 3, "{text}");
    }

    #[test]
    fn rejects_zero_records_and_reader_rejects_zero_count() {
        let palette = test_palette();
        let mut stamp = golden_stamp();
        stamp.records.clear();
        let err = encode_stamp(&stamp, &palette).unwrap_err();
        assert!(err.offenders.iter().any(|o| o.contains("zero voxel records")));

        let mut reader_stamp = tiny_stamp("S");
        reader_stamp.records.clear();
        let bytes = encode_raw(&["TestMoss"], &[reader_stamp], true);
        let err = decode_structural(&bytes).unwrap_err();
        assert!(err.offenders.iter().any(|o| o.contains("zero voxel records")));
    }

    #[test]
    fn rejects_duplicate_stamp_names() {
        let bytes = encode_raw(
            &["TestMoss"],
            &[tiny_stamp("Same"), tiny_stamp("Same")],
            true,
        );
        let err = decode_structural(&bytes).unwrap_err();
        assert!(err.offenders.iter().any(|o| o.contains("duplicate stamp name")));
    }

    #[test]
    fn rejects_bad_name_count_and_material_indices_together() {
        let mut stamp = tiny_stamp("S");
        stamp.records[0].material = 9;
        let bytes = encode_raw(&[], &[stamp.clone()], true);
        let err = decode_structural(&bytes).unwrap_err();
        assert!(err.offenders.iter().any(|o| o.contains("outside 1..=255")));
        assert!(err
            .offenders
            .iter()
            .any(|o| o.contains("material index 9 is outside name table")));
    }

    #[test]
    fn rejects_unsorted_and_duplicate_coordinates() {
        let mut stamp = tiny_stamp("S");
        stamp.bounds = [2, 1, 1];
        stamp.records = vec![
            PackRecord { cell: [1, 0, 0], material: 0, normal: 0 },
            PackRecord { cell: [0, 0, 0], material: 0, normal: 0 },
            PackRecord { cell: [0, 0, 0], material: 0, normal: 0 },
        ];
        let bytes = encode_raw(&["TestMoss"], &[stamp], true);
        let err = decode_structural(&bytes).unwrap_err();
        let text = err.offenders.join("\n");
        assert!(text.contains("not sorted by (z, y, x)"));
        assert!(text.contains("duplicate or repeated record coordinate"));
    }

    #[test]
    fn rejects_hash_mismatch() {
        let palette = test_palette();
        let mut bytes = encode_stamp(&golden_stamp(), &palette).unwrap();
        // Flip a record byte near the end (keep structure valid).
        let last = bytes.len() - 1;
        bytes[last] ^= 0x01;
        let err = decode_structural(&bytes).unwrap_err();
        assert!(err
            .offenders
            .iter()
            .any(|o| o.contains("content hash mismatch")));
    }

    #[test]
    fn writer_sorts_records_and_name_table() {
        let palette = test_palette();
        let mut stamp = golden_stamp();
        stamp.records.reverse();
        let bytes = encode_stamp(&stamp, &palette).unwrap();
        let pack = decode(&bytes, &palette).unwrap();
        assert_eq!(pack.names, vec!["TestMoss", "TestStone"]);
        let coords: Vec<_> = pack.stamps[0].records.iter().map(|r| r.cell).collect();
        let mut sorted = coords.clone();
        sorted.sort_by_key(|c| sort_key(*c));
        assert_eq!(coords, sorted);
    }

    // --- deterministic reader fuzzing ------------------------------------

    struct Lcg(u64);

    impl Lcg {
        fn new(seed: u64) -> Self {
            Self(seed)
        }

        fn next(&mut self) -> u64 {
            self.0 = self
                .0
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1_442_695_040_888_963_407);
            self.0
        }

        fn below(&mut self, bound: usize) -> usize {
            if bound == 0 {
                0
            } else {
                (self.next() % bound as u64) as usize
            }
        }

        fn byte(&mut self) -> u8 {
            (self.next() >> 33) as u8
        }
    }

    fn mutate(base: &[u8], rng: &mut Lcg) -> Vec<u8> {
        let mut bytes = base.to_vec();
        match rng.below(5) {
            0 => {
                let index = rng.below(bytes.len());
                bytes[index] ^= 1 << rng.below(8);
            }
            1 => {
                let index = rng.below(bytes.len());
                bytes.truncate(index);
            }
            2 => {
                let index = rng.below(bytes.len());
                bytes.insert(index, rng.byte());
            }
            3 => {
                let index = rng.below(bytes.len());
                bytes[index] = rng.byte();
            }
            _ => {
                bytes.push(rng.byte());
                bytes.push(rng.byte());
            }
        }
        bytes
    }

    #[test]
    fn arbitrary_bytes_never_panic_the_pack_reader() {
        let palette = test_palette();
        let mut rng = Lcg::new(0x5eed_0000_0000_0001);
        for len in 0..=512 {
            let mut bytes = vec![0u8; len];
            for byte in &mut bytes {
                *byte = rng.byte();
            }
            let _ = decode(&bytes, &palette);
            let _ = decode_structural(&bytes);
        }
    }

    #[test]
    fn mutated_packs_never_panic_the_reader() {
        let palette = test_palette();
        let base = encode_stamp(&golden_stamp(), &palette).unwrap();
        let mut rng = Lcg::new(0x5eed_0000_0000_0002);
        for _ in 0..2_000 {
            let bytes = mutate(&base, &mut rng);
            let _ = decode(&bytes, &palette);
            let _ = decode_structural(&bytes);
        }
    }

    #[test]
    fn every_truncation_of_a_valid_pack_is_an_error() {
        let palette = test_palette();
        let base = encode_stamp(&golden_stamp(), &palette).unwrap();
        for len in 0..base.len() {
            assert!(
                decode(&base[..len], &palette).is_err(),
                "prefix of {len} bytes decoded successfully"
            );
        }
    }
}
