//! The smooth region a free-form fit takes from a scan: grown over the
//! scan's noise, stopped at its creases.

use kernel_api::{KernelQueries, SmoothGrowRequest, TriMesh};
use kernel_ogeom::QUERIES;

/// A 1 mm grid over x in -20..20 and y in 0..20: a dome-like patch for
/// x ≤ 0 meeting, along x = 0, a patch that leaves it 20° steeper, a
/// crease. With `noise`, every height moves by up to that much, the same
/// pseudo-random amounts on every run.
fn creased_panel(noise: f32) -> TriMesh {
    let (nx, ny) = (41u32, 21u32);
    let mut state = 0x2545_f491_u32;
    let mut jitter = || {
        state ^= state << 13;
        state ^= state >> 17;
        state ^= state << 5;
        (state as f32 / u32::MAX as f32 * 2.0 - 1.0) * noise
    };
    let tilt = 20f32.to_radians().tan();
    let mut positions = Vec::new();
    for j in 0..ny {
        for i in 0..nx {
            let (x, y) = (i as f32 - 20.0, j as f32);
            let z = if x <= 0.0 {
                0.01 * (x * x + y * y)
            } else {
                0.01 * y * y + x * tilt
            };
            positions.push([x, y, z + jitter()]);
        }
    }
    let mut indices = Vec::new();
    for j in 0..ny - 1 {
        for i in 0..nx - 1 {
            let a = j * nx + i;
            let (b, c, d) = (a + 1, a + nx, a + nx + 1);
            indices.extend([a, b, d, a, d, c]);
        }
    }
    TriMesh {
        positions,
        indices,
        ..TriMesh::default()
    }
}

fn grown(mesh: &TriMesh) -> Vec<[f32; 3]> {
    let seed = [-10.0, 10.0, 0.01 * (100.0 + 100.0)];
    let region = QUERIES
        .grow_smooth(
            mesh,
            &SmoothGrowRequest {
                seeds: vec![seed],
                crease_deg: 8.0,
            },
        )
        .unwrap();
    region
        .vertices
        .iter()
        .map(|v| mesh.positions[*v as usize])
        .collect()
}

/// Over a scan with 0.1 mm of noise on a 1 mm grid (enough to turn
/// neighbouring triangles by several degrees), the region from a point of
/// the dome holds all of it short of the crease's own row and stops
/// within a ring of the 20° crease, as it does on the same panel without
/// noise.
#[test]
fn a_smooth_region_covers_the_noisy_patch_and_stops_at_its_crease() {
    for noise in [0.0, 0.1] {
        let points = grown(&creased_panel(noise));
        let dome = 20 * 21;
        let inside = points.iter().filter(|p| p[0] <= -1.0).count();
        assert!(
            inside == dome,
            "noise {noise}: {inside} of the dome's {dome} points"
        );
        assert!(
            points.iter().all(|p| p[0] <= 1.0),
            "noise {noise}: no further than a ring past the crease"
        );
    }
}
