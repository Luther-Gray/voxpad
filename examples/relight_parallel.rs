//! Parallel relight measurement matching the app's remesh path.
//!
//! Run with:
//!   cargo run --release --example relight_parallel
//!
//! This repeats the dense scene from `voxpad-core/examples/relight_bench.rs`
//! and measures the bevy task-pool path the editor actually uses.

use bevy::tasks::{ComputeTaskPool, ParallelSlice, TaskPool};
use glam::IVec3;
use std::time::Instant;
use voxpad_core::grid::VoxelGrid;
use voxpad_core::light::{light_affects_chunk, EmissiveIndex, Light, EMISSIVE_CELL_BUDGET};
use voxpad_core::mesh::{mesh_chunk_lit, FaceQuad};
use voxpad_core::palette::demo_palette;

fn scene() -> (VoxelGrid, usize) {
    let mut grid = VoxelGrid::new([512, 512, 512]);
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
    for y in 1..=10 {
        for z in 240..=249 {
            for x in 240..=249 {
                grid.set(IVec3::new(x, y, z), 6);
                cells += 1;
            }
        }
    }
    (grid, cells)
}

fn main() {
    let pool = ComputeTaskPool::get_or_init(TaskPool::default);
    let (grid, cells) = scene();
    let palette = demo_palette();
    let glow = |slot: u8| palette.material(slot).map_or(0.0, |material| material.glow);
    let bounds = (IVec3::ZERO, IVec3::splat(511));
    let emissive = EmissiveIndex::build(
        grid.occupied_sorted(),
        glow,
        EMISSIVE_CELL_BUDGET,
    );
    let lights = [Light {
        id: 0,
        position: [256.0, 180.0, 256.0],
        tint: [255, 240, 210],
        intensity: 1.0,
        radius: 180.0,
        enabled: true,
    }];
    let chunks = grid.chunk_keys_sorted();

    let serial_start = Instant::now();
    let mut serial_quads = 0usize;
    for &coord in &chunks {
        serial_quads += mesh_chunk_lit(
            |cell| grid.get(cell),
            glow,
            coord,
            &lights,
            &emissive,
            bounds,
        )
        .len();
    }
    let serial_ms = serial_start.elapsed().as_secs_f64() * 1000.0;

    let parallel_start = Instant::now();
    let parallel: Vec<(IVec3, Vec<FaceQuad>)> = chunks
        .par_splat_map(pool, None, |_, coords| {
            coords
                .iter()
                .map(|&coord| {
                    (
                        coord,
                        mesh_chunk_lit(
                            |cell| grid.get(cell),
                            glow,
                            coord,
                            &lights,
                            &emissive,
                            bounds,
                        ),
                    )
                })
                .collect::<Vec<_>>()
        })
        .into_iter()
        .flatten()
        .collect();
    let parallel_ms = parallel_start.elapsed().as_secs_f64() * 1000.0;
    let parallel_quads: usize = parallel.iter().map(|(_, quads)| quads.len()).sum();

    // Incremental: move the light 64 along +X, rebuild only the union of the
    // old and new falloff spheres, in parallel like the app.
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
    let incremental: Vec<(IVec3, Vec<FaceQuad>)> = affected
        .par_splat_map(pool, None, |_, coords| {
            coords
                .iter()
                .map(|&coord| {
                    (
                        coord,
                        mesh_chunk_lit(
                            |cell| grid.get(cell),
                            glow,
                            coord,
                            &moved_lights,
                            &emissive,
                            bounds,
                        ),
                    )
                })
                .collect::<Vec<_>>()
        })
        .into_iter()
        .flatten()
        .collect();
    let incremental_ms = incremental_start.elapsed().as_secs_f64() * 1000.0;

    println!(
        "threads={} voxels={cells} chunks={} quads={parallel_quads}",
        pool.thread_num(),
        chunks.len(),
    );
    println!("serial_ms={serial_ms:.2} (quads={serial_quads})");
    println!("parallel_ms={parallel_ms:.2}");
    println!(
        "incremental_chunks={} of {} incremental_ms={incremental_ms:.2} incremental_quads={}",
        affected.len(),
        chunks.len(),
        incremental.iter().map(|(_, quads)| quads.len()).sum::<usize>(),
    );

    // Typical authoring case: the default 32-unit radius moving 32 units.
    let mut small = lights[0].clone();
    small.position = [256.0, 40.0, 256.0];
    small.radius = 32.0;
    let mut small_moved = small.clone();
    small_moved.position = [288.0, 40.0, 256.0];
    let small_chunks: Vec<IVec3> = chunks
        .iter()
        .copied()
        .filter(|&coord| {
            light_affects_chunk(small.position, small.radius, coord)
                || light_affects_chunk(small_moved.position, small_moved.radius, coord)
        })
        .collect();
    let small_start = Instant::now();
    for &coord in &small_chunks {
        mesh_chunk_lit(
            |cell| grid.get(cell),
            glow,
            coord,
            std::slice::from_ref(&small_moved),
            &emissive,
            bounds,
        );
    }
    let small_serial_ms = small_start.elapsed().as_secs_f64() * 1000.0;

    let small_lights = [small_moved];
    let small_parallel_start = Instant::now();
    let _small_parallel: Vec<Vec<FaceQuad>> = small_chunks
        .par_splat_map(pool, None, |_, coords| {
            coords
                .iter()
                .map(|&coord| {
                    mesh_chunk_lit(
                        |cell| grid.get(cell),
                        glow,
                        coord,
                        &small_lights,
                        &emissive,
                        bounds,
                    )
                })
                .collect::<Vec<_>>()
        })
        .into_iter()
        .flatten()
        .collect();
    let small_parallel_ms = small_parallel_start.elapsed().as_secs_f64() * 1000.0;
    println!(
        "small_chunks={} of {} serial_ms={small_serial_ms:.2} parallel_ms={small_parallel_ms:.2}",
        small_chunks.len(),
        chunks.len(),
    );
}
