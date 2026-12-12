//! Native project format `.voxpad` (ROADMAP §5, C8): tagged-section binary,
//! deterministic, atomically written.
//!
//! ```text
//! b"VPAD" | u16 version = 1 | section*
//! section = { 4-byte tag, u64 payload length, payload }
//! ```
//!
//! Required sections: `META` (RON), `VOXL` (composite of visible layers),
//! `MATB` (saved slot -> opaque material id). Optional: `LAYR` (the layer
//! stack; a v1-compatible extension documented in ROADMAP_NOTES.md), `LIGH`
//! (preview lights), and `CAMR` (camera pose). Unknown tags are skipped on read.

use crate::chunk::CHUNK_VOL;
use crate::grid::{valid_dims, Layer, LayerStack, VoxelGrid, LAYER_MAX};
use crate::io_util::{atomic_write, ByteReader, ByteWriter, FormatError};
use crate::light::{Light, LIGHT_MAX};
use crate::palette::Palette;
use glam::IVec3;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::path::Path;

pub const MAGIC: [u8; 4] = *b"VPAD";
pub const VERSION: u16 = 1;
const TAG_META: [u8; 4] = *b"META";
const TAG_VOXL: [u8; 4] = *b"VOXL";
const TAG_MATB: [u8; 4] = *b"MATB";
const TAG_LAYR: [u8; 4] = *b"LAYR";
const TAG_LIGH: [u8; 4] = *b"LIGH";
const TAG_CAMR: [u8; 4] = *b"CAMR";
const ZSTD_LEVEL: i32 = 3;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ProjectMeta {
    pub name: String,
    pub dims: [u16; 3],
    pub anchor: [u16; 3],
    pub placement_flags: u8,
    pub palette_signature: String,
}

impl ProjectMeta {
    pub fn new(name: impl Into<String>, dims: [u16; 3], palette_signature: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            dims,
            anchor: [0, 0, 0],
            placement_flags: 0,
            palette_signature: palette_signature.into(),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct CameraPose {
    pub position: [f32; 3],
    pub target: [f32; 3],
    pub radius: f32,
}

#[derive(Clone, Debug)]
pub struct Project {
    pub meta: ProjectMeta,
    pub layers: LayerStack,
    pub lights: Vec<Light>,
    pub camera: Option<CameraPose>,
}

impl Project {
    pub fn new(name: impl Into<String>, palette: &Palette) -> Self {
        let dims = crate::grid::DEFAULT_DIMS;
        Self {
            meta: ProjectMeta::new(name, dims, palette.identifier_signature()),
            layers: LayerStack::new(dims),
            lights: Vec::new(),
            camera: None,
        }
    }
}

fn push_section(out: &mut ByteWriter, tag: [u8; 4], payload: &[u8]) {
    out.raw(&tag);
    out.u64(payload.len() as u64);
    out.raw(payload);
}

pub fn encode_project(project: &Project, palette: &Palette) -> Result<Vec<u8>, FormatError> {
    let mut errors = FormatError::default();
    if !valid_dims(project.meta.dims) {
        errors.push(format!(
            "working volume {:?} is not one of 32/64/128/256/512 per axis",
            project.meta.dims
        ));
    }
    if project.layers.dims() != project.meta.dims {
        errors.push(format!(
            "META dims {:?} do not match the layer stack {:?}",
            project.meta.dims,
            project.layers.dims()
        ));
    }
    if project.layers.layers.is_empty() {
        errors.push("project has no layers");
    }
    if project.layers.layers.len() > LAYER_MAX {
        errors.push(format!(
            "project has {} layers; the saved cap is {LAYER_MAX}",
            project.layers.layers.len()
        ));
    }
    if project.layers.active >= project.layers.layers.len() {
        errors.push(format!(
            "active layer {} is outside the {} saved layers",
            project.layers.active,
            project.layers.layers.len()
        ));
    }
    if project.meta.placement_flags & crate::pack::FLAG_RESERVED_MASK != 0 {
        errors.push(format!(
            "placement_flags 0x{:02x} sets reserved bits",
            project.meta.placement_flags
        ));
    }
    for (axis, axis_name) in ["x", "y", "z"].iter().enumerate() {
        if project.meta.dims[axis] == 0
            || project.meta.anchor[axis] >= project.meta.dims[axis].max(1)
        {
            errors.push(format!(
                "project anchor_{axis_name} {} is outside dims {}",
                project.meta.anchor[axis], project.meta.dims[axis]
            ));
        }
    }

    // Every slot ever written into any layer must resolve in the palette.
    let mut used_slots = BTreeSet::new();
    for layer in &project.layers.layers {
        if layer.name.is_empty() {
            errors.push("a layer has an empty name");
        }
        for (_, slot) in layer.grid.occupied_sorted() {
            used_slots.insert(slot);
        }
    }
    let mut bad_slots = BTreeSet::new();
    for &slot in &used_slots {
        match palette.material(slot) {
            None => {
                bad_slots.insert(slot);
                errors.push(format!("layer data uses unknown palette slot {slot}"));
            }
            Some(material) if material.identifier == 0 => {
                bad_slots.insert(slot);
                errors.push(format!(
                    "layer data uses air slot {slot} ({:?}); air must be absence",
                    material.id
                ));
            }
            Some(_) => {}
        }
    }

    if project.lights.len() > LIGHT_MAX {
        errors.push(format!(
            "project has {} lights; the preview cap is {LIGHT_MAX}",
            project.lights.len()
        ));
    }
    let mut light_ids = BTreeSet::new();
    for light in &project.lights {
        if !light_ids.insert(light.id) {
            errors.push(format!("duplicate light id {}", light.id));
        }
        if !light.intensity.is_finite() || light.intensity < 0.0 {
            errors.push(format!("light {} has invalid intensity {}", light.id, light.intensity));
        }
        if !light.radius.is_finite() || light.radius < 0.0 {
            errors.push(format!("light {} has invalid radius {}", light.id, light.radius));
        }
        if !light.position.iter().all(|value| value.is_finite()) {
            errors.push(format!("light {} has a non-finite position", light.id));
        }
    }
    if !errors.is_empty() {
        return Err(errors);
    }

    let mut meta = project.meta.clone();
    meta.palette_signature = palette.identifier_signature().to_owned();
    let meta_payload = ron::ser::to_string(&meta).map_err(|err| {
        FormatError::new(format!("could not encode META as RON: {err}"))
    })?;

    let composite = project.layers.composite();
    let voxl_payload = encode_chunk_list(&composite)?;

    let mut matb = ByteWriter::new();
    matb.u16(used_slots.len() as u16);
    for slot in &used_slots {
        let material = palette.material(*slot).expect("validated above");
        matb.u8(*slot);
        matb.string_u16(&material.id)?;
    }

    let mut layr = ByteWriter::new();
    layr.u16(project.layers.active as u16);
    layr.u16(project.layers.layers.len() as u16);
    for layer in &project.layers.layers {
        layr.string_u16(&layer.name)?;
        layr.u8(u8::from(layer.visible));
        let payload = encode_chunk_list(&layer.grid)?;
        layr.raw(&payload);
    }

    let mut out = ByteWriter::new();
    out.raw(&MAGIC);
    out.u16(VERSION);
    push_section(&mut out, TAG_META, meta_payload.as_bytes());
    push_section(&mut out, TAG_VOXL, &voxl_payload);
    push_section(&mut out, TAG_MATB, &matb.finish());
    push_section(&mut out, TAG_LAYR, &layr.finish());
    if !project.lights.is_empty() {
        let mut lights = project.lights.clone();
        lights.sort_by_key(|light| light.id);
        let mut ligh = ByteWriter::new();
        ligh.u16(lights.len() as u16);
        for light in &lights {
            ligh.u8(light.id);
            for value in light.position {
                ligh.f32(value);
            }
            for value in light.tint {
                ligh.u8(value);
            }
            ligh.f32(light.intensity);
            ligh.f32(light.radius);
            ligh.u8(u8::from(light.enabled));
        }
        push_section(&mut out, TAG_LIGH, &ligh.finish());
    }
    if let Some(camera) = project.camera {
        let mut camr = ByteWriter::new();
        for value in camera.position {
            camr.f32(value);
        }
        for value in camera.target {
            camr.f32(value);
        }
        camr.f32(camera.radius);
        push_section(&mut out, TAG_CAMR, &camr.finish());
    }
    Ok(out.finish())
}

fn encode_chunk_list(grid: &VoxelGrid) -> Result<Vec<u8>, FormatError> {
    let chunks = grid.raw_chunks_sorted();
    let mut out = ByteWriter::new();
    out.u32(chunks.len() as u32);
    for (coord, bytes) in chunks {
        let compressed = zstd::bulk::compress(bytes, ZSTD_LEVEL).map_err(|err| {
            FormatError::new(format!("zstd compression failed for chunk {coord:?}: {err}"))
        })?;
        out.i32(coord.x);
        out.i32(coord.y);
        out.i32(coord.z);
        out.u32(compressed.len() as u32);
        out.raw(&compressed);
    }
    Ok(out.finish())
}

pub fn decode_project(bytes: &[u8], palette: &Palette) -> Result<Project, FormatError> {
    if bytes.len() < 6 {
        return Err(FormatError::new("file is too short for a .voxpad header"));
    }
    if bytes[0..4] != MAGIC {
        return Err(FormatError::new(format!(
            "bad magic: expected VPAD, got {:?}",
            String::from_utf8_lossy(&bytes[0..4])
        )));
    }
    let version = u16::from_le_bytes([bytes[4], bytes[5]]);
    if version != VERSION {
        return Err(FormatError::new(format!(
            "unsupported project version {version}; this editor implements version {VERSION}"
        )));
    }

    let mut reader = ByteReader::new(&bytes[6..]);
    let mut sections: BTreeMap<[u8; 4], &[u8]> = BTreeMap::new();
    let mut errors = FormatError::default();
    while !reader.eof() {
        let tag = match reader.bytes(4) {
            Ok(tag) => [tag[0], tag[1], tag[2], tag[3]],
            Err(err) => {
                errors.merge(err);
                break;
            }
        };
        let length = match reader.u64() {
            Ok(length) => length,
            Err(err) => {
                errors.merge(err);
                break;
            }
        };
        let Ok(length) = usize::try_from(length) else {
            errors.push(format!("section {:?} declares an unrepresentable length", tag));
            break;
        };
        let payload = match reader.bytes(length) {
            Ok(payload) => payload,
            Err(err) => {
                errors.merge(err);
                break;
            }
        };
        let known = [
            TAG_META, TAG_VOXL, TAG_MATB, TAG_LAYR, TAG_LIGH, TAG_CAMR,
        ]
        .contains(&tag);
        if known && sections.insert(tag, payload).is_some() {
            errors.push(format!("duplicate section {:?}", tag));
        }
    }
    if !errors.is_empty() {
        return Err(errors);
    }

    let Some(meta_payload) = sections.get(&TAG_META) else {
        return Err(FormatError::new("missing required META section"));
    };
    let meta: ProjectMeta = ron::from_str(std::str::from_utf8(meta_payload).map_err(|_| {
        FormatError::new("META payload is not valid UTF-8")
    })?)
    .map_err(|err| FormatError::new(format!("META RON could not be parsed: {err}")))?;

    if !valid_dims(meta.dims) {
        errors.push(format!(
            "META dims {:?} are not one of 32/64/128/256/512 per axis",
            meta.dims
        ));
    }
    if meta.placement_flags & crate::pack::FLAG_RESERVED_MASK != 0 {
        errors.push(format!(
            "META placement_flags 0x{:02x} sets reserved bits",
            meta.placement_flags
        ));
    }
    if !valid_dims(meta.dims) {
        // VoxelGrid construction asserts the dimension contract; stop here so
        // a corrupt header cannot panic the loader.
        return Err(errors);
    }
    for (axis, axis_name) in ["x", "y", "z"].iter().enumerate() {
        if meta.anchor[axis] >= meta.dims[axis].max(1) {
            errors.push(format!(
                "META anchor_{axis_name} {} is outside dims {}",
                meta.anchor[axis], meta.dims[axis]
            ));
        }
    }

    let Some(matb_payload) = sections.get(&TAG_MATB) else {
        return Err(errors_with(errors, "missing required MATB section"));
    };
    let Some(voxl_payload) = sections.get(&TAG_VOXL) else {
        return Err(errors_with(errors, "missing required VOXL section"));
    };

    let slot_map = match decode_matb(matb_payload, palette, &mut errors) {
        Some(map) => map,
        None => return Err(errors),
    };

    let Some(composite) = decode_chunk_list(voxl_payload, meta.dims, &slot_map, &mut errors) else {
        return Err(errors);
    };

    let layers = if let Some(layr_payload) = sections.get(&TAG_LAYR) {
        match decode_layers(layr_payload, meta.dims, &slot_map, &mut errors) {
            Some(layers) => layers,
            None => return Err(errors),
        }
    } else {
        LayerStack::from_layers(
            meta.dims,
            vec![Layer {
                name: "Layer 1".to_owned(),
                visible: true,
                grid: composite,
            }],
            0,
        )
    };

    let camera = if let Some(camr_payload) = sections.get(&TAG_CAMR) {
        match decode_camera(camr_payload) {
            Ok(camera) => Some(camera),
            Err(err) => {
                errors.merge(err);
                None
            }
        }
    } else {
        None
    };

    let lights = if let Some(ligh_payload) = sections.get(&TAG_LIGH) {
        match decode_lights(ligh_payload) {
            Ok(lights) => lights,
            Err(err) => {
                errors.merge(err);
                Vec::new()
            }
        }
    } else {
        Vec::new()
    };

    if !errors.is_empty() {
        return Err(errors);
    }

    Ok(Project {
        meta,
        layers,
        lights,
        camera,
    })
}

fn errors_with(mut errors: FormatError, message: &str) -> FormatError {
    errors.push(message);
    errors
}

fn decode_camera(payload: &[u8]) -> Result<CameraPose, FormatError> {
    if payload.len() != 28 {
        return Err(FormatError::new(format!(
            "CAMR payload is {} bytes, expected 28",
            payload.len()
        )));
    }
    let mut reader = ByteReader::new(payload);
    Ok(CameraPose {
        position: [reader.f32()?, reader.f32()?, reader.f32()?],
        target: [reader.f32()?, reader.f32()?, reader.f32()?],
        radius: reader.f32()?,
    })
}

fn decode_lights(payload: &[u8]) -> Result<Vec<Light>, FormatError> {
    let mut reader = ByteReader::new(payload);
    let count = reader.u16()? as usize;
    let mut errors = FormatError::default();
    if count > LIGHT_MAX {
        errors.push(format!(
            "LIGH has {count} lights; the preview cap is {LIGHT_MAX}"
        ));
    }
    let mut lights = Vec::with_capacity(count);
    let mut ids = BTreeSet::new();
    let mut previous_id: Option<u8> = None;
    for index in 0..count {
        let id = reader.u8()?;
        if !ids.insert(id) {
            errors.push(format!("LIGH duplicate light id {id}"));
        }
        if let Some(previous) = previous_id {
            if id <= previous {
                errors.push(format!(
                    "LIGH lights must be in ascending id order: {previous} then {id}"
                ));
            }
        }
        previous_id = Some(id);
        let position = [reader.f32()?, reader.f32()?, reader.f32()?];
        let tint = [reader.u8()?, reader.u8()?, reader.u8()?];
        let intensity = reader.f32()?;
        let radius = reader.f32()?;
        let flags = reader.u8()?;
        if flags & !1 != 0 {
            errors.push(format!(
                "LIGH light #{index} sets reserved flag bits (0x{flags:02x})"
            ));
        }
        if !intensity.is_finite() || intensity < 0.0 {
            errors.push(format!("LIGH light {id} has invalid intensity {intensity}"));
        }
        if !radius.is_finite() || radius < 0.0 {
            errors.push(format!("LIGH light {id} has invalid radius {radius}"));
        }
        if !position.iter().all(|value| value.is_finite()) {
            errors.push(format!("LIGH light {id} has a non-finite position"));
        }
        lights.push(Light {
            id,
            position,
            tint,
            intensity,
            radius,
            enabled: flags & 1 != 0,
        });
    }
    if !reader.eof() {
        errors.push(format!(
            "LIGH has {} trailing byte(s)",
            reader.remaining()
        ));
    }
    errors.into_result(lights)
}

fn decode_matb(
    payload: &[u8],
    palette: &Palette,
    errors: &mut FormatError,
) -> Option<BTreeMap<u8, u8>> {
    let mut reader = ByteReader::new(payload);
    let count = match reader.u16() {
        Ok(count) => count,
        Err(err) => {
            errors.merge(err);
            return None;
        }
    };
    let mut map = BTreeMap::new();
    let mut previous_slot: Option<u8> = None;
    for index in 0..count {
        let slot = match reader.u8() {
            Ok(slot) => slot,
            Err(err) => {
                errors.merge(err);
                return None;
            }
        };
        let id = match reader.string_u16() {
            Ok(id) => id,
            Err(err) => {
                errors.merge(err);
                return None;
            }
        };
        if id.is_empty() {
            errors.push(format!("MATB entry #{index} has an empty material id"));
        }
        if let Some(previous) = previous_slot {
            if slot <= previous {
                errors.push(format!(
                    "MATB slots must be ascending: {previous} then {slot}"
                ));
            }
        }
        previous_slot = Some(slot);
        if map.contains_key(&slot) {
            errors.push(format!("MATB slot {slot} appears more than once"));
            continue;
        }
        match palette.slot_of_id(id) {
            None => errors.push(format!(
                "MATB slot {slot} id {id:?} is missing from the loaded palette"
            )),
            Some(current) if palette.is_air_slot(current) => errors.push(format!(
                "MATB slot {slot} id {id:?} resolves to the palette's air material"
            )),
            Some(current) => {
                map.insert(slot, current);
            }
        }
    }
    if !reader.eof() {
        errors.push(format!(
            "MATB has {} trailing byte(s)",
            reader.remaining()
        ));
    }
    Some(map)
}

fn decode_chunk_list(
    payload: &[u8],
    dims: [u16; 3],
    slot_map: &BTreeMap<u8, u8>,
    errors: &mut FormatError,
) -> Option<VoxelGrid> {
    let mut reader = ByteReader::new(payload);
    let count = match reader.u32() {
        Ok(count) => count,
        Err(err) => {
            errors.merge(err);
            return None;
        }
    };
    if count as usize > reader.remaining() / 12 + 1 {
        errors.push(format!(
            "chunk count {count} is implausible for {} payload bytes",
            reader.remaining()
        ));
        return None;
    }

    let mut grid = VoxelGrid::new(dims);
    let mut seen = HashSet::new();
    let mut previous: Option<(i32, i32, i32)> = None;
    let mut missing_slots: BTreeSet<u8> = BTreeSet::new();

    for chunk_index in 0..count {
        let x = match reader.i32() {
            Ok(value) => value,
            Err(err) => {
                errors.merge(err);
                return None;
            }
        };
        let y = match reader.i32() {
            Ok(value) => value,
            Err(err) => {
                errors.merge(err);
                return None;
            }
        };
        let z = match reader.i32() {
            Ok(value) => value,
            Err(err) => {
                errors.merge(err);
                return None;
            }
        };
        let compressed_len = match reader.u32() {
            Ok(value) => value as usize,
            Err(err) => {
                errors.merge(err);
                return None;
            }
        };
        let compressed = match reader.bytes(compressed_len) {
            Ok(bytes) => bytes,
            Err(err) => {
                errors.merge(err);
                return None;
            }
        };
        let coord = IVec3::new(x, y, z);
        let key = (z, y, x);
        if let Some(previous) = previous {
            if key <= previous {
                errors.push(format!(
                    "chunk #{chunk_index} coord {coord:?} is not in ascending (z, y, x) order"
                ));
            }
        }
        previous = Some(key);
        if !seen.insert(coord) {
            errors.push(format!("duplicate chunk coord {coord:?}"));
            continue;
        }
        if !grid.chunk_in_bounds(coord) {
            errors.push(format!("chunk coord {coord:?} is outside META dims {dims:?}"));
            continue;
        }
        let raw = match zstd::bulk::decompress(compressed, CHUNK_VOL) {
            Ok(raw) if raw.len() == CHUNK_VOL => raw,
            Ok(raw) => {
                errors.push(format!(
                    "chunk {coord:?} decompressed to {} bytes, expected {CHUNK_VOL}",
                    raw.len()
                ));
                continue;
            }
            Err(err) => {
                errors.push(format!("chunk {coord:?} could not be decompressed: {err}"));
                continue;
            }
        };
        let mut remapped = raw;
        for slot in &mut remapped {
            if *slot != 0 {
                match slot_map.get(slot) {
                    Some(current) => *slot = *current,
                    None => {
                        missing_slots.insert(*slot);
                        *slot = 0;
                    }
                }
            }
        }
        if let Err(err) = grid.insert_raw_chunk(coord, &remapped) {
            errors.push(err);
        }
    }
    for slot in missing_slots {
        errors.push(format!(
            "saved slot {slot} has no MATB material mapping"
        ));
    }
    if !reader.eof() {
        errors.push(format!(
            "chunk list has {} trailing byte(s)",
            reader.remaining()
        ));
    }
    Some(grid)
}

fn decode_layers(
    payload: &[u8],
    dims: [u16; 3],
    slot_map: &BTreeMap<u8, u8>,
    errors: &mut FormatError,
) -> Option<LayerStack> {
    let mut reader = ByteReader::new(payload);
    let active = match reader.u16() {
        Ok(active) => active as usize,
        Err(err) => {
            errors.merge(err);
            return None;
        }
    };
    let count = match reader.u16() {
        Ok(count) => count as usize,
        Err(err) => {
            errors.merge(err);
            return None;
        }
    };
    if count == 0 {
        errors.push("LAYR contains zero layers");
        return None;
    }
    if count > LAYER_MAX {
        errors.push(format!(
            "LAYR declares {count} layers; the cap is {LAYER_MAX}"
        ));
        return None;
    }
    if active >= count {
        errors.push(format!("LAYR active layer {active} is outside {count} layers"));
    }

    let mut layers = Vec::with_capacity(count);
    for index in 0..count {
        let name = match reader.string_u16() {
            Ok(name) => name.to_owned(),
            Err(err) => {
                errors.merge(err);
                return None;
            }
        };
        if name.is_empty() {
            errors.push(format!("LAYR layer #{index} has an empty name"));
        }
        let visible = match reader.u8() {
            Ok(value) => value != 0,
            Err(err) => {
                errors.merge(err);
                return None;
            }
        };
        let chunk_count = match reader.u32() {
            Ok(value) => value,
            Err(err) => {
                errors.merge(err);
                return None;
            }
        };
        if chunk_count as usize > reader.remaining() / 12 + 1 {
            errors.push(format!(
                "LAYR layer {name:?} declares {chunk_count} chunks with only {} bytes left",
                reader.remaining()
            ));
            return None;
        }
        let mut layer_grid = VoxelGrid::new(dims);
        let mut seen = HashSet::new();
        let mut previous: Option<(i32, i32, i32)> = None;
        let mut missing_slots: BTreeSet<u8> = BTreeSet::new();
        for chunk_index in 0..chunk_count {
            let x = match reader.i32() {
                Ok(value) => value,
                Err(err) => {
                    errors.merge(err);
                    return None;
                }
            };
            let y = match reader.i32() {
                Ok(value) => value,
                Err(err) => {
                    errors.merge(err);
                    return None;
                }
            };
            let z = match reader.i32() {
                Ok(value) => value,
                Err(err) => {
                    errors.merge(err);
                    return None;
                }
            };
            let compressed_len = match reader.u32() {
                Ok(value) => value as usize,
                Err(err) => {
                    errors.merge(err);
                    return None;
                }
            };
            let compressed = match reader.bytes(compressed_len) {
                Ok(bytes) => bytes,
                Err(err) => {
                    errors.merge(err);
                    return None;
                }
            };
            let coord = IVec3::new(x, y, z);
            let key = (z, y, x);
            if let Some(previous) = previous {
                if key <= previous {
                    errors.push(format!(
                        "LAYR layer {name:?} chunk #{chunk_index} is not in ascending (z, y, x) order"
                    ));
                }
            }
            previous = Some(key);
            if !seen.insert(coord) {
                errors.push(format!("LAYR layer {name:?} has duplicate chunk {coord:?}"));
                continue;
            }
            if !layer_grid.chunk_in_bounds(coord) {
                errors.push(format!(
                    "LAYR layer {name:?} chunk {coord:?} is outside META dims {dims:?}"
                ));
                continue;
            }
            let raw = match zstd::bulk::decompress(compressed, CHUNK_VOL) {
                Ok(raw) if raw.len() == CHUNK_VOL => raw,
                Ok(raw) => {
                    errors.push(format!(
                        "LAYR layer {name:?} chunk {coord:?} decompressed to {} bytes",
                        raw.len()
                    ));
                    continue;
                }
                Err(err) => {
                    errors.push(format!(
                        "LAYR layer {name:?} chunk {coord:?} could not be decompressed: {err}"
                    ));
                    continue;
                }
            };
            let mut remapped = raw;
            for slot in &mut remapped {
                if *slot != 0 {
                    match slot_map.get(slot) {
                        Some(current) => *slot = *current,
                        None => {
                            missing_slots.insert(*slot);
                            *slot = 0;
                        }
                    }
                }
            }
            if let Err(err) = layer_grid.insert_raw_chunk(coord, &remapped) {
                errors.push(err);
            }
        }
        for slot in missing_slots {
            errors.push(format!(
                "LAYR layer {name:?}: saved slot {slot} has no MATB material mapping"
            ));
        }
        layers.push(Layer {
            name,
            visible,
            grid: layer_grid,
        });
    }
    if !reader.eof() {
        errors.push(format!(
            "LAYR has {} trailing byte(s)",
            reader.remaining()
        ));
    }
    let active = if count == 0 { 0 } else { active.min(count - 1) };
    Some(LayerStack::from_layers(dims, layers, active))
}

pub fn save_project(path: &Path, project: &Project, palette: &Palette) -> Result<(), FormatError> {
    let bytes = encode_project(project, palette)?;
    atomic_write(path, &bytes).map_err(|err| {
        FormatError::new(format!("cannot write project {}: {err}", path.display()))
    })
}

pub fn load_project(path: &Path, palette: &Palette) -> Result<Project, FormatError> {
    let bytes = std::fs::read(path).map_err(|err| {
        FormatError::new(format!("cannot read project {}: {err}", path.display()))
    })?;
    decode_project(&bytes, palette)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::palette::test_palette;

    fn sample_project() -> Project {
        let palette = test_palette();
        let dims = [64, 64, 64];
        let mut layers = LayerStack::new(dims);
        layers.layers[0].name = "Base".to_owned();
        layers.layers[0].grid.set(IVec3::new(1, 2, 3), 1);
        layers.layers[0].grid.set(IVec3::new(40, 2, 3), 1);
        layers.add_layer("Detail");
        layers.layers[1].grid.set(IVec3::new(1, 2, 3), 2);
        layers.layers[1].visible = false;
        Project {
            meta: ProjectMeta::new("Ruin", dims, palette.identifier_signature()),
            layers,
            lights: vec![
                Light {
                    id: 0,
                    position: [4.5, 12.0, 4.5],
                    tint: [255, 240, 210],
                    intensity: 1.0,
                    radius: 32.0,
                    enabled: true,
                },
                Light {
                    id: 3,
                    position: [20.0, 4.0, 20.0],
                    tint: [80, 120, 255],
                    intensity: 0.4,
                    radius: 10.0,
                    enabled: false,
                },
            ],
            camera: Some(CameraPose {
                position: [1.0, 2.0, 3.0],
                target: [4.0, 5.0, 6.0],
                radius: 9.5,
            }),
        }
    }

    #[test]
    fn round_trips_layers_meta_and_camera() {
        let palette = test_palette();
        let project = sample_project();
        let bytes = encode_project(&project, &palette).unwrap();
        let decoded = decode_project(&bytes, &palette).unwrap();
        assert_eq!(decoded.meta.name, "Ruin");
        assert_eq!(decoded.meta.dims, [64, 64, 64]);
        assert_eq!(decoded.layers.layers.len(), 2);
        assert_eq!(decoded.layers.layers[0].name, "Base");
        assert!(!decoded.layers.layers[1].visible);
        assert_eq!(decoded.layers.active, 1);
        assert_eq!(
            decoded.layers.layers[0].grid.get(IVec3::new(1, 2, 3)),
            1
        );
        assert_eq!(
            decoded.layers.layers[1].grid.get(IVec3::new(1, 2, 3)),
            2
        );
        assert_eq!(decoded.camera, project.camera);
        assert_eq!(decoded.lights, project.lights);
        // Visible composite only contains the base layer.
        let composite = decoded.layers.composite();
        assert_eq!(composite.get(IVec3::new(1, 2, 3)), 1);
        assert_eq!(composite.get(IVec3::new(40, 2, 3)), 1);
    }

    #[test]
    fn encode_is_byte_identical_twice_and_after_reload() {
        let palette = test_palette();
        let project = sample_project();
        let first = encode_project(&project, &palette).unwrap();
        let second = encode_project(&project, &palette).unwrap();
        assert_eq!(first, second);
        let decoded = decode_project(&first, &palette).unwrap();
        let third = encode_project(&decoded, &palette).unwrap();
        assert_eq!(first, third);
    }

    #[test]
    fn missing_palette_ids_are_reported_together() {
        let palette = test_palette();
        let bytes = encode_project(&sample_project(), &palette).unwrap();
        let smaller = crate::palette::parse_palette_json(
            r#"{
              "format": "voxpad-palette/1",
              "materials": [
                { "id": "TestAir", "identifier": 0, "phase": "PASSABLE", "ramp": [[0,0,0],[0,0,0],[0,0,0],[0,0,0],[0,0,0]] }
              ]
            }"#
            .as_bytes(),
        )
        .unwrap();
        let err = decode_project(&bytes, &smaller).unwrap_err();
        let text = err.offenders.join("\n");
        assert!(text.contains("TestMoss"));
        assert!(text.contains("TestStone"));
    }

    #[test]
    fn slots_are_remapped_through_material_ids() {
        let palette = test_palette();
        let bytes = encode_project(&sample_project(), &palette).unwrap();
        // Reordered palette: TestStone becomes slot 1, TestMoss slot 2.
        let reordered = crate::palette::parse_palette_json(
            r#"{
              "format": "voxpad-palette/1",
              "materials": [
                { "id": "TestAir", "identifier": 0, "phase": "PASSABLE", "ramp": [[0,0,0],[0,0,0],[0,0,0],[0,0,0],[0,0,0]] },
                { "id": "TestStone", "identifier": 2, "phase": "SOLID", "ramp": [[0,0,0],[0,0,0],[0,0,0],[0,0,0],[0,0,0]] },
                { "id": "TestMoss", "identifier": 1, "phase": "SOLID", "ramp": [[0,0,0],[0,0,0],[0,0,0],[0,0,0],[0,0,0]] }
              ]
            }"#
            .as_bytes(),
        )
        .unwrap();
        let decoded = decode_project(&bytes, &reordered).unwrap();
        assert_eq!(decoded.layers.layers[0].grid.get(IVec3::new(1, 2, 3)), 2);
        assert_eq!(decoded.layers.layers[1].grid.get(IVec3::new(1, 2, 3)), 1);
    }

    #[test]
    fn rejects_bad_magic_and_version() {
        let palette = test_palette();
        assert!(decode_project(b"NOPE", &palette).is_err());
        let mut bytes = encode_project(&sample_project(), &palette).unwrap();
        bytes[4] = 99;
        let err = decode_project(&bytes, &palette).unwrap_err();
        assert!(err.offenders.iter().any(|o| o.contains("unsupported project version")));
    }

    #[test]
    fn ligh_section_is_order_independent_and_capped() {
        let palette = test_palette();
        let normal = sample_project();
        let mut reversed = sample_project();
        reversed.lights.reverse();
        assert_eq!(
            encode_project(&normal, &palette).unwrap(),
            encode_project(&reversed, &palette).unwrap()
        );

        let mut too_many = sample_project();
        for id in 0..9u8 {
            too_many.lights.push(Light {
                id,
                ..Light::default()
            });
        }
        let err = encode_project(&too_many, &palette).unwrap_err();
        assert!(err.offenders.iter().any(|o| o.contains("preview cap")));
    }

    #[test]
    fn lights_never_change_pack_bytes() {
        use crate::pack::{encode_stamp, ExportRecord, ExportStamp};
        let palette = test_palette();

        let stamp_for = |project: &Project| {
            let composite = project.layers.composite();
            let (min, max) = composite.tight_bounds().unwrap();
            let extent = max - min + IVec3::ONE;
            let records = composite
                .occupied_sorted()
                .into_iter()
                .map(|(cell, slot)| {
                    let local = cell - min;
                    ExportRecord {
                        cell: [local.x as u16, local.y as u16, local.z as u16],
                        material_slot: slot,
                        normal: 0,
                    }
                })
                .collect();
            let stamp = ExportStamp {
                name: "TestRuin".to_owned(),
                bounds: [extent.x as u16, extent.y as u16, extent.z as u16],
                anchor: [0, 0, 0],
                flags: 0,
                records,
            };
            encode_stamp(&stamp, &palette).unwrap()
        };

        let with_lights = sample_project();
        let mut without_lights = sample_project();
        without_lights.lights.clear();
        assert_eq!(stamp_for(&with_lights), stamp_for(&without_lights));
    }

    #[test]
    fn encode_is_independent_of_cell_insertion_order() {
        let palette = test_palette();
        let dims = [64, 64, 64];
        let mut a = Project {
            meta: ProjectMeta::new("Order", dims, palette.identifier_signature()),
            layers: LayerStack::new(dims),
            lights: Vec::new(),
            camera: None,
        };
        a.layers.layers[0].grid.set(IVec3::new(1, 2, 3), 1);
        a.layers.layers[0].grid.set(IVec3::new(9, 8, 7), 2);
        let mut b = Project {
            meta: ProjectMeta::new("Order", dims, palette.identifier_signature()),
            layers: LayerStack::new(dims),
            lights: Vec::new(),
            camera: None,
        };
        // Reverse order of insertion, and reverse key discovery.
        b.layers.layers[0].grid.set(IVec3::new(9, 8, 7), 2);
        b.layers.layers[0].grid.set(IVec3::new(1, 2, 3), 1);
        let bytes_a = encode_project(&a, &palette).unwrap();
        let bytes_b = encode_project(&b, &palette).unwrap();
        assert_eq!(bytes_a, bytes_b, "HashMaps must never leak into the file");
    }

    #[test]
    fn composite_is_deterministic() {
        let dims = [64, 64, 64];
        let mut stack = LayerStack::new(dims);
        stack.add_layer("Upper");
        stack.layers[0].grid.set(IVec3::new(1, 1, 1), 1);
        stack.layers[0].grid.set(IVec3::new(2, 2, 2), 1);
        stack.layers[1].grid.set(IVec3::new(2, 2, 2), 2);
        let first = stack.composite().occupied_sorted();
        let second = stack.composite().occupied_sorted();
        assert_eq!(first, second);
        assert_eq!(first.len(), 2);
    }

    #[test]
    fn save_and_load_through_disk() {
        let palette = test_palette();
        let dir = std::env::temp_dir().join(format!("voxpad-project-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("project.voxpad");
        save_project(&path, &sample_project(), &palette).unwrap();
        let loaded = load_project(&path, &palette).unwrap();
        assert_eq!(loaded.meta.name, "Ruin");
        let bytes = std::fs::read(&path).unwrap();
        assert!(bytes.starts_with(b"VPAD"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn layer_visibility_is_preserved_and_export_composite_respects_it() {
        let palette = test_palette();
        let bytes = encode_project(&sample_project(), &palette).unwrap();
        let decoded = decode_project(&bytes, &palette).unwrap();
        let mut visible = decoded.clone();
        visible.layers.layers[1].visible = true;
        assert_eq!(
            visible.layers.composite().get(IVec3::new(1, 2, 3)),
            2,
            "top visible layer wins after toggling"
        );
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
    fn arbitrary_bytes_never_panic_the_project_reader() {
        let palette = test_palette();
        let mut rng = Lcg::new(0x5eed_0000_0000_0003);
        for len in 0..=512 {
            let mut bytes = vec![0u8; len];
            for byte in &mut bytes {
                *byte = rng.byte();
            }
            let _ = decode_project(&bytes, &palette);
        }

        // Valid magic/version with random tagged sections.
        for _ in 0..500 {
            let mut out = ByteWriter::new();
            out.raw(&MAGIC);
            out.u16(VERSION);
            for _ in 0..rng.below(6) {
                let tag = [rng.byte(), rng.byte(), rng.byte(), rng.byte()];
                out.raw(&tag);
                let len = rng.below(96) as u64;
                out.u64(len);
                let mut payload = vec![0u8; len as usize];
                for byte in &mut payload {
                    *byte = rng.byte();
                }
                out.raw(&payload);
            }
            let _ = decode_project(&out.finish(), &palette);
        }
    }

    #[test]
    fn mutated_projects_never_panic_the_reader() {
        let palette = test_palette();
        let base = encode_project(&sample_project(), &palette).unwrap();
        let mut rng = Lcg::new(0x5eed_0000_0000_0004);
        for _ in 0..2_000 {
            let bytes = mutate(&base, &mut rng);
            let _ = decode_project(&bytes, &palette);
        }
    }

    #[test]
    fn truncated_projects_never_panic_or_half_decode() {
        let palette = test_palette();
        let base = encode_project(&sample_project(), &palette).unwrap();
        for len in 0..base.len() {
            match decode_project(&base[..len], &palette) {
                Ok(project) => {
                    // A prefix can still be valid when the cut only removed
                    // optional trailing sections, but it must stay coherent.
                    assert!(!project.layers.layers.is_empty());
                    assert!(valid_dims(project.meta.dims));
                }
                Err(err) => assert!(!err.offenders.is_empty()),
            }
        }
    }

    #[test]
    fn oversized_chunk_decompression_is_rejected() {
        let bomb = zstd::bulk::compress(&vec![0u8; CHUNK_VOL * 8], 3).unwrap();
        let mut payload = ByteWriter::new();
        payload.u32(1);
        payload.i32(0);
        payload.i32(0);
        payload.i32(0);
        payload.u32(bomb.len() as u32);
        payload.raw(&bomb);
        let mut errors = FormatError::default();
        let _ = decode_chunk_list(
            &payload.finish(),
            [32, 32, 32],
            &BTreeMap::new(),
            &mut errors,
        );
        assert!(
            !errors.is_empty(),
            "a chunk expanding past CHUNK_VOL must be rejected"
        );
    }

    #[test]
    fn layer_count_cap_is_enforced_on_read_and_write() {
        let palette = test_palette();
        let mut project = sample_project();
        while project.layers.layers.len() <= LAYER_MAX {
            project.layers.add_layer("Extra");
        }
        let err = encode_project(&project, &palette).unwrap_err();
        assert!(err.offenders.iter().any(|o| o.contains("saved cap")));

        let mut payload = ByteWriter::new();
        payload.u16(0);
        payload.u16((LAYER_MAX + 1) as u16);
        let mut errors = FormatError::default();
        assert!(decode_layers(
            &payload.finish(),
            [32, 32, 32],
            &BTreeMap::new(),
            &mut errors
        )
        .is_none());
        assert!(errors.offenders.iter().any(|o| o.contains("the cap is")));
    }
}
