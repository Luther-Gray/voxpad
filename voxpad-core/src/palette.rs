//! Palette bridge (ROADMAP §4). The game exports `palette.json`; voxpad reads
//! it, never writes it. Material IDs are opaque byte strings — no case
//! folding, trimming or Unicode normalisation anywhere.

use crate::io_util::FormatError;
use serde::Deserialize;

pub const PALETTE_FORMAT: &str = "voxpad-palette/1";
pub const MAX_PAINTABLE_MATERIALS: usize = 255;
/// Air + up to 255 paintable materials fit in the u8 slot space.
pub const MAX_PALETTE_MATERIALS: usize = 256;

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "UPPERCASE")]
pub enum Phase {
    Solid,
    Liquid,
    Gas,
    Passable,
}

#[derive(Clone, Debug)]
pub struct Material {
    pub id: String,
    pub identifier: u8,
    pub phase: Phase,
    pub ramp: Vec<[u8; 3]>,
    pub transparency: f32,
    pub glow: f32,
    pub glow_color: [u8; 3],
    pub flammable: bool,
    pub indestructible: bool,
}

impl Material {
    /// Uniform-tone ramp sample, linear between adjacent stops. The palette
    /// loader guarantees at least two stops.
    pub fn sample_ramp(&self, t: f32) -> [u8; 3] {
        let stops = self.ramp.len();
        if stops == 0 {
            return [0, 0, 0];
        }
        if stops == 1 {
            return self.ramp[0];
        }
        let t = t.clamp(0.0, 1.0);
        let scaled = t * (stops - 1) as f32;
        let index = (scaled.floor() as usize).min(stops - 1);
        let next = (index + 1).min(stops - 1);
        let frac = scaled - index as f32;
        let a = self.ramp[index];
        let b = self.ramp[next];
        [
            (a[0] as f32 + (b[0] as f32 - a[0] as f32) * frac).round() as u8,
            (a[1] as f32 + (b[1] as f32 - a[1] as f32) * frac).round() as u8,
            (a[2] as f32 + (b[2] as f32 - a[2] as f32) * frac).round() as u8,
        ]
    }

    /// Mid-ramp (t = 0.5) base colour used when light preview is off.
    pub fn base_color(&self) -> [u8; 3] {
        self.sample_ramp(0.5)
    }
}

#[derive(Clone, Debug)]
pub struct Palette {
    materials: Vec<Material>,
    note: String,
    identifier_signature: String,
}

impl Palette {
    pub fn materials(&self) -> &[Material] {
        &self.materials
    }

    pub fn note(&self) -> &str {
        &self.note
    }

    pub fn identifier_signature(&self) -> &str {
        &self.identifier_signature
    }

    /// Slot ↔ material index in file order.
    pub fn material(&self, slot: u8) -> Option<&Material> {
        self.materials.get(slot as usize)
    }

    pub fn slot_of_id(&self, id: &str) -> Option<u8> {
        self.materials
            .iter()
            .position(|m| m.id.as_bytes() == id.as_bytes())
            .map(|i| i as u8)
    }

    /// Slot of the material whose game identifier is 0. Guaranteed to exist by
    /// the loader.
    pub fn air_slot(&self) -> u8 {
        self.materials
            .iter()
            .position(|m| m.identifier == 0)
            .expect("palette loader guarantees an air material") as u8
    }

    pub fn is_air_slot(&self, slot: u8) -> bool {
        self.material(slot)
            .is_some_and(|m| m.identifier == 0)
    }

    /// Non-air material count: the `materials: N of 255` budget display.
    pub fn paintable_count(&self) -> usize {
        self.materials.iter().filter(|m| m.identifier != 0).count()
    }

    pub fn paintable_slots(&self) -> impl Iterator<Item = u8> + '_ {
        self.materials
            .iter()
            .enumerate()
            .filter(|(_, m)| m.identifier != 0)
            .map(|(i, _)| i as u8)
    }

    pub fn len(&self) -> usize {
        self.materials.len()
    }

    pub fn is_empty(&self) -> bool {
        self.materials.is_empty()
    }
}

#[derive(Deserialize)]
struct PaletteFile {
    format: String,
    #[serde(default)]
    note: String,
    #[serde(default)]
    identifier_signature: String,
    materials: Vec<MaterialFile>,
}

#[derive(Deserialize)]
struct MaterialFile {
    id: String,
    identifier: u8,
    phase: Phase,
    ramp: Vec<[u8; 3]>,
    #[serde(default)]
    transparency: f32,
    #[serde(default)]
    glow: f32,
    #[serde(default)]
    glow_color: [u8; 3],
    #[serde(default)]
    flags: MaterialFlags,
}

#[derive(Default, Deserialize)]
struct MaterialFlags {
    #[serde(default)]
    flammable: bool,
    #[serde(default)]
    indestructible: bool,
}

/// Parse and validate a palette. Fails closed, listing every offender.
pub fn parse_palette_json(bytes: &[u8]) -> Result<Palette, FormatError> {
    let file: PaletteFile = serde_json::from_slice(bytes).map_err(|err| {
        FormatError::new(format!("palette JSON could not be parsed: {err}"))
    })?;

    let mut errors = FormatError::default();
    if file.format != PALETTE_FORMAT {
        errors.push(format!(
            "palette format must be {PALETTE_FORMAT:?}, got {:?}",
            file.format
        ));
    }
    if file.materials.len() > MAX_PALETTE_MATERIALS {
        errors.push(format!(
            "palette has {} materials; u8 slots allow at most {MAX_PALETTE_MATERIALS} (air + {MAX_PAINTABLE_MATERIALS} paintable)",
            file.materials.len()
        ));
    }
    let paintable = file
        .materials
        .iter()
        .filter(|material| material.identifier != 0)
        .count();
    if paintable > MAX_PAINTABLE_MATERIALS {
        errors.push(format!(
            "palette has {paintable} paintable materials; the budget is {MAX_PAINTABLE_MATERIALS}"
        ));
    }

    let mut seen_identifiers: Vec<(u8, usize)> = Vec::new();
    let mut seen_ids: Vec<(String, usize)> = Vec::new();
    for (index, material) in file.materials.iter().enumerate() {
        if material.id.is_empty() {
            errors.push(format!("material #{index} has an empty id"));
        }
        if material.ramp.len() < 2 {
            errors.push(format!(
                "material {:?} ramp has {} sample(s); at least 2 are required",
                material.id,
                material.ramp.len()
            ));
        }
        if let Some((_, count)) = seen_identifiers
            .iter_mut()
            .find(|(identifier, _)| *identifier == material.identifier)
        {
            *count += 1;
        } else {
            seen_identifiers.push((material.identifier, 1));
        }
        if let Some((_, count)) = seen_ids
            .iter_mut()
            .find(|(id, _)| id.as_bytes() == material.id.as_bytes())
        {
            *count += 1;
        } else {
            seen_ids.push((material.id.clone(), 1));
        }
    }

    for (identifier, count) in seen_identifiers.iter().filter(|(_, count)| *count > 1) {
        errors.push(format!(
            "duplicate material identifier {identifier} appears {count} times"
        ));
    }
    for (id, count) in seen_ids.iter().filter(|(_, count)| *count > 1) {
        errors.push(format!("duplicate material id {id:?} appears {count} times"));
    }
    if !file.materials.iter().any(|material| material.identifier == 0) {
        errors.push("palette has no air material (identifier 0)".to_owned());
    }

    let materials: Vec<Material> = file
        .materials
        .into_iter()
        .map(|material| Material {
            id: material.id,
            identifier: material.identifier,
            phase: material.phase,
            ramp: material.ramp,
            transparency: material.transparency,
            glow: material.glow,
            glow_color: material.glow_color,
            flammable: material.flags.flammable,
            indestructible: material.flags.indestructible,
        })
        .collect();

    errors.into_result(Palette {
        materials,
        note: file.note,
        identifier_signature: file.identifier_signature,
    })
}

pub fn load_palette(path: &std::path::Path) -> Result<Palette, FormatError> {
    let bytes = std::fs::read(path).map_err(|err| {
        FormatError::new(format!("cannot read palette {}: {err}", path.display()))
    })?;
    parse_palette_json(&bytes)
}

/// A small self-contained palette so the editor is usable without a copy of
/// the game's exported palette. Tests use their own `Test*` palette instead.
pub fn demo_palette() -> Palette {
    parse_palette_json(DEMO_PALETTE_JSON.as_bytes())
        .expect("embedded demo palette is valid")
}

const DEMO_PALETTE_JSON: &str = r#"
{
  "format": "voxpad-palette/1",
  "note": "Built-in demo palette. Load the game's voxpad_palette.json for real material identity.",
  "identifier_signature": "demo",
  "materials": [
    { "id": "Air", "identifier": 0, "phase": "PASSABLE",
      "ramp": [[0,0,0],[0,0,0],[0,0,0],[0,0,0],[0,0,0]],
      "transparency": 1.0, "glow": 0.0, "glow_color": [0,0,0],
      "flags": { "flammable": false, "indestructible": false } },
    { "id": "Moss", "identifier": 1, "phase": "SOLID",
      "ramp": [[31,58,32],[44,78,39],[60,101,49],[76,123,58],[96,143,70]],
      "transparency": 0.0, "glow": 0.0, "glow_color": [0,0,0],
      "flags": { "flammable": true, "indestructible": false } },
    { "id": "Stone", "identifier": 2, "phase": "SOLID",
      "ramp": [[55,57,61],[75,77,82],[97,99,104],[121,123,128],[146,148,153]],
      "transparency": 0.0, "glow": 0.0, "glow_color": [0,0,0],
      "flags": { "flammable": false, "indestructible": false } },
    { "id": "Wood", "identifier": 3, "phase": "SOLID",
      "ramp": [[58,36,22],[82,53,32],[108,72,44],[133,92,58],[158,113,74]],
      "transparency": 0.0, "glow": 0.0, "glow_color": [0,0,0],
      "flags": { "flammable": true, "indestructible": false } },
    { "id": "Bark", "identifier": 4, "phase": "SOLID",
      "ramp": [[38,27,20],[54,39,28],[72,53,38],[92,69,50],[112,86,63]],
      "transparency": 0.0, "glow": 0.0, "glow_color": [0,0,0],
      "flags": { "flammable": true, "indestructible": false } },
    { "id": "Glass", "identifier": 5, "phase": "SOLID",
      "ramp": [[116,148,158],[146,178,186],[176,208,214],[204,229,233],[228,245,247]],
      "transparency": 0.55, "glow": 0.0, "glow_color": [0,0,0],
      "flags": { "flammable": false, "indestructible": false } },
    { "id": "EmberGlow", "identifier": 6, "phase": "SOLID",
      "ramp": [[92,26,18],[150,48,25],[208,83,33],[239,139,53],[255,205,122]],
      "transparency": 0.0, "glow": 1.0, "glow_color": [255,142,64],
      "flags": { "flammable": false, "indestructible": false } },
    { "id": "Water", "identifier": 7, "phase": "LIQUID",
      "ramp": [[22,46,74],[30,65,101],[41,86,130],[55,110,160],[76,137,187]],
      "transparency": 0.35, "glow": 0.0, "glow_color": [0,0,0],
      "flags": { "flammable": false, "indestructible": false } }
  ]
}
"#;

#[cfg(test)]
pub(crate) fn test_palette_json() -> &'static str {
    r#"
    {
      "format": "voxpad-palette/1",
      "note": "synthetic",
      "identifier_signature": "TestAir|TestMoss|TestStone",
      "materials": [
        { "id": "TestAir", "identifier": 0, "phase": "PASSABLE",
          "ramp": [[0,0,0],[0,0,0],[0,0,0],[0,0,0],[0,0,0]],
          "transparency": 1.0, "glow": 0.0, "glow_color": [0,0,0],
          "flags": { "flammable": false, "indestructible": false } },
        { "id": "TestMoss", "identifier": 1, "phase": "SOLID",
          "ramp": [[10,20,30],[20,40,50],[30,60,70],[40,80,90],[50,100,110]],
          "transparency": 0.0, "glow": 0.0, "glow_color": [0,0,0],
          "flags": { "flammable": true, "indestructible": false } },
        { "id": "TestStone", "identifier": 2, "phase": "SOLID",
          "ramp": [[60,60,60],[80,80,80],[100,100,100],[120,120,120],[140,140,140]],
          "transparency": 0.0, "glow": 0.0, "glow_color": [0,0,0],
          "flags": { "flammable": false, "indestructible": true } }
      ]
    }
    "#
}

#[cfg(test)]
pub(crate) fn test_palette() -> Palette {
    parse_palette_json(test_palette_json().as_bytes()).expect("synthetic palette")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn synthetic_palette_resolves() {
        let palette = test_palette();
        assert_eq!(palette.len(), 3);
        assert_eq!(palette.air_slot(), 0);
        assert_eq!(palette.paintable_count(), 2);
        assert_eq!(palette.slot_of_id("TestMoss"), Some(1));
        assert_eq!(palette.slot_of_id("testmoss"), None, "ids are byte-exact");
        assert_eq!(
            palette.material(2).unwrap().base_color(),
            [100, 100, 100],
            "mid-ramp is the flat/base color"
        );
    }

    #[test]
    fn variable_length_ramps_are_sampled_uniformly() {
        let json = r#"
        { "format": "voxpad-palette/1", "materials": [
          { "id": "Air", "identifier": 0, "phase": "PASSABLE", "ramp": [[0,0,0],[0,0,0]] },
          { "id": "Two", "identifier": 1, "phase": "SOLID", "ramp": [[0,0,0],[100,200,50]] }
        ] }
        "#;
        let palette = parse_palette_json(json.as_bytes()).unwrap();
        let material = palette.material(1).unwrap();
        assert_eq!(material.sample_ramp(0.0), [0, 0, 0]);
        assert_eq!(material.sample_ramp(0.5), [50, 100, 25]);
        assert_eq!(material.sample_ramp(1.0), [100, 200, 50]);
        assert_eq!(material.sample_ramp(-1.0), [0, 0, 0]);
        assert_eq!(material.sample_ramp(2.0), [100, 200, 50]);
    }

    #[test]
    fn duplicate_identifiers_are_all_reported() {
        let json = r#"
        { "format": "voxpad-palette/1", "materials": [
          { "id": "A", "identifier": 0, "phase": "PASSABLE", "ramp": [[0,0,0],[0,0,0],[0,0,0],[0,0,0],[0,0,0]] },
          { "id": "B", "identifier": 2, "phase": "SOLID", "ramp": [[0,0,0],[0,0,0],[0,0,0],[0,0,0],[0,0,0]] },
          { "id": "C", "identifier": 2, "phase": "SOLID", "ramp": [[0,0,0],[0,0,0],[0,0,0],[0,0,0],[0,0,0]] },
          { "id": "D", "identifier": 2, "phase": "SOLID", "ramp": [[0,0,0],[0,0,0],[0,0,0],[0,0,0],[0,0,0]] }
        ] }
        "#;
        let err = parse_palette_json(json.as_bytes()).unwrap_err();
        assert!(err
            .offenders
            .iter()
            .any(|o| o.contains("duplicate material identifier 2") && o.contains("3 times")));
    }

    #[test]
    fn wrong_format_and_missing_air_are_reported_together() {
        let json = r#"
        { "format": "something-else", "materials": [
          { "id": "A", "identifier": 1, "phase": "SOLID", "ramp": [[0,0,0],[0,0,0],[0,0,0],[0,0,0],[0,0,0]] }
        ] }
        "#;
        let err = parse_palette_json(json.as_bytes()).unwrap_err();
        assert!(err.offenders.iter().any(|o| o.contains("format must be")));
        assert!(err.offenders.iter().any(|o| o.contains("no air material")));
    }

    #[test]
    fn demo_palette_is_valid_and_has_budget() {
        let palette = demo_palette();
        assert!(palette.paintable_count() <= MAX_PAINTABLE_MATERIALS);
        assert_eq!(palette.air_slot(), 0);
    }
}
