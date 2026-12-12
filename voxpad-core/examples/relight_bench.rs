//! Dense-volume relight measurement for the Phase 8A gate.
//!
//! Run with:
//!   cargo run --release -p voxpad-core --example relight_bench

use glam::IVec3;
use std::time::Instant;
use voxpad_core::grid::VoxelGrid;
use voxpad_core::light::{light_affects_chunk, EmissiveIndex, Light, EMISSIVE_CELL_BUDGET};
use voxpad_core::mesh::{mesh_chunk, mesh_chunk_lit};
use voxpad_core::palette::demo_palette;

fn main() {
    let dims = [512, 512, 512];
    let mut grid = VoxelGrid::new(dims);

    // A dense 512 × 512 floor plus a 512 × 64 wall: a plausible full-volume
    // structure with lots of exposed surface, without allocating a solid cube.
    let mut cells = 0usize;
    for z in 0..512 {
        for x in 0..512 {
            grid.set(IVec3::new(x, 0, z), 2);
            cells += 1;
        }
    }
    for y in 1..64 {
        for z in 0..512 {
            grid.set(IVec3::new(256, y, z), 2);
            cells += 1;
        }
    }
    // A dense emissive block so the spill index is actually exercised.
    for y in 1..=10 {
        for z in 240..=249 {
            for x in 240..=249 {
                grid.set(IVec3::new(x, y, z), 6);
                cells += 1;
            }
        }
    }

    let palette = demo_palette();
    let glow = |slot: u8| palette.material(slot).map_or(0.0, |material| material.glow);
    let bounds = (IVec3::ZERO, IVec3::splat(511));
    let occupied = grid.occupied_sorted();
    let index_start = Instant::now();
    let emissive = EmissiveIndex::build(occupied.iter().copied(), glow, EMISSIVE_CELL_BUDGET);
    let index_ms = index_start.elapsed().as_secs_f64() * 1000.0;

    let lights = [Light {
        id: 0,
        position: [256.0, 180.0, 256.0],
        tint: [255, 240, 210],
        intensity: 1.0,
        radius: 180.0,
        enabled: true,
    }];

    let chunks = grid.chunk_keys_sorted();
    let mut total_quads = 0usize;
    let lit_start = Instant::now();
    for &coord in &chunks {
        total_quads += mesh_chunk_lit(
            |cell| grid.get(cell),
            glow,
            coord,
            &lights,
            &emissive,
            bounds,
        )
        .len();
    }
    let lit_ms = lit_start.elapsed().as_secs_f64() * 1000.0;

    // Incremental relight: the light moves along +X by 64; only chunks within
    // either the old or the new falloff sphere need remeshing.
    let mut moved = lights[0].clone();
    moved.position = [320.0, 180.0, 256.0];
    let affected: Vec<IVec3> = chunks
        .iter()
        .copied()
        .filter(|&coord| {
            light_affects_chunk(lights[0].position, lights[0].radius, coord)
                || light_affects_chunk(moved.position, moved.radius, coord)
        })
        .collect();
    let incremental_start = Instant::now();
    let moved_lights = [moved];
    for &coord in &affected {
        mesh_chunk_lit(
            |cell| grid.get(cell),
            glow,
            coord,
            &moved_lights,
            &emissive,
            bounds,
        );
    }
    let incremental_ms = incremental_start.elapsed().as_secs_f64() * 1000.0;

    let off_start = Instant::now();
    let mut off_quads = 0usize;
    for &coord in &chunks {
        off_quads += mesh_chunk(|cell| grid.get(cell), coord).len();
    }
    let off_ms = off_start.elapsed().as_secs_f64() * 1000.0;

    println!(
        "voxels={cells} chunks={} emissive_sources={}{} index_ms={index_ms:.2} \
         lit_ms={lit_ms:.2} off_ms={off_ms:.2} lit_quads={total_quads} off_quads={off_quads}",
        chunks.len(),
        emissive.len(),
        if emissive.truncated { " (truncated)" } else { "" },
    );
    println!(
        "relight_chunks={} of {} incremental_ms={incremental_ms:.2}",
        affected.len(),
        chunks.len(),
    );

    // Mini-viewport frame cost: composite + tight bounds, now once per dirty
    // batch. Averaged over a few passes (this is the per-batch cost).
    let mut stack = voxpad_core::grid::LayerStack::new(dims);
    stack.layers[0].grid = grid;
    let mini_start = Instant::now();
    for _ in 0..5 {
        let composite = stack.composite();
        let _ = composite.tight_bounds();
    }
    let mini_ms = mini_start.elapsed().as_secs_f64() * 1000.0 / 5.0;
    println!("mini_frame_ms={mini_ms:.2}");
}
