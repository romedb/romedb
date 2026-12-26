//! Distance functions for vector graphs that use the wide registers of the processor.
//!
//! The graph library is compiled for the oldest x86-64 processors, so its own functions
//! handle four components at a time. These handle eight and give the same distances up
//! to rounding. They order candidates only: a search computes the distance of each
//! result again from the stored vector.
use crate::Result;
use usearch::Index as Graph;

/// Give `graph` a faster distance function if this processor has one for it. Graphs
/// with half-precision components keep the library's function.
pub(crate) fn use_wide_registers(graph: &mut Graph) -> Result<()> {
    #[cfg(target_arch = "x86_64")]
    if graph.scalar_kind() == usearch::ScalarKind::F32
        && is_x86_feature_detected!("avx2")
        && is_x86_feature_detected!("fma")
    {
        let dimensions = graph.dimensions();
        let distance = if graph.metric_kind() == usearch::MetricKind::Cos {
            x86::unit_cosine
        } else {
            x86::squared_l2
        };
        <f32 as usearch::VectorType>::change_metric(
            graph,
            Box::new(move |a, b| {
                // SAFETY: the graph passes two of its vectors, which have `dimensions`
                // components each, and the processor was checked above.
                unsafe {
                    distance(
                        std::slice::from_raw_parts(a, dimensions),
                        std::slice::from_raw_parts(b, dimensions),
                    )
                }
            }),
        )
        .map_err(crate::ann::native)?;
    }
    #[cfg(not(target_arch = "x86_64"))]
    let _ = graph;
    Ok(())
}

#[cfg(target_arch = "x86_64")]
mod x86 {
    use std::arch::x86_64::*;

    /// Copies eight components at once. `_mm256_loadu_ps` checks its pointers on every call
    /// in a build with debug assertions, which took longer than the arithmetic.
    #[target_feature(enable = "avx2,fma")]
    fn load(components: &[f32; 8]) -> __m256 {
        // SAFETY: both types are 32 bytes of plain numbers.
        unsafe { std::mem::transmute(*components) }
    }

    /// Sums that run next to each other. A multiply-add takes several cycles and two start
    /// in each, so one sum after another would leave most of them unused.
    const SUMS: usize = 8;

    /// The cosine distance of vectors that both have length 1, as every vector of a cosine
    /// graph does: the index scales them before it adds or searches them.
    #[target_feature(enable = "avx2,fma")]
    pub(super) unsafe fn unit_cosine(a: &[f32], b: &[f32]) -> f32 {
        let mut dot = [_mm256_setzero_ps(); SUMS];
        let (a_blocks, a_rest) = a.as_chunks::<8>();
        let (b_blocks, b_rest) = b.as_chunks::<8>();
        let (a_rows, a_blocks) = a_blocks.as_chunks::<SUMS>();
        let (b_rows, b_blocks) = b_blocks.as_chunks::<SUMS>();
        for (x, y) in a_rows.iter().zip(b_rows) {
            dot[0] = _mm256_fmadd_ps(load(&x[0]), load(&y[0]), dot[0]);
            dot[1] = _mm256_fmadd_ps(load(&x[1]), load(&y[1]), dot[1]);
            dot[2] = _mm256_fmadd_ps(load(&x[2]), load(&y[2]), dot[2]);
            dot[3] = _mm256_fmadd_ps(load(&x[3]), load(&y[3]), dot[3]);
            dot[4] = _mm256_fmadd_ps(load(&x[4]), load(&y[4]), dot[4]);
            dot[5] = _mm256_fmadd_ps(load(&x[5]), load(&y[5]), dot[5]);
            dot[6] = _mm256_fmadd_ps(load(&x[6]), load(&y[6]), dot[6]);
            dot[7] = _mm256_fmadd_ps(load(&x[7]), load(&y[7]), dot[7]);
        }
        for ((x, y), dot) in a_blocks.iter().zip(b_blocks).zip(&mut dot) {
            *dot = _mm256_fmadd_ps(load(x), load(y), *dot);
        }
        let rest = a_rest.iter().zip(b_rest).map(|(x, y)| x * y);
        1.0 - (sum(dot) + rest.sum::<f32>())
    }

    #[target_feature(enable = "avx2,fma")]
    pub(super) unsafe fn squared_l2(a: &[f32], b: &[f32]) -> f32 {
        let mut squares = [_mm256_setzero_ps(); SUMS];
        let (a_blocks, a_rest) = a.as_chunks::<8>();
        let (b_blocks, b_rest) = b.as_chunks::<8>();
        let (a_rows, a_blocks) = a_blocks.as_chunks::<SUMS>();
        let (b_rows, b_blocks) = b_blocks.as_chunks::<SUMS>();
        for (x, y) in a_rows.iter().zip(b_rows) {
            squares[0] = add_square(&x[0], &y[0], squares[0]);
            squares[1] = add_square(&x[1], &y[1], squares[1]);
            squares[2] = add_square(&x[2], &y[2], squares[2]);
            squares[3] = add_square(&x[3], &y[3], squares[3]);
            squares[4] = add_square(&x[4], &y[4], squares[4]);
            squares[5] = add_square(&x[5], &y[5], squares[5]);
            squares[6] = add_square(&x[6], &y[6], squares[6]);
            squares[7] = add_square(&x[7], &y[7], squares[7]);
        }
        for ((x, y), squares) in a_blocks.iter().zip(b_blocks).zip(&mut squares) {
            *squares = add_square(x, y, *squares);
        }
        let rest = a_rest.iter().zip(b_rest).map(|(x, y)| (x - y) * (x - y));
        sum(squares) + rest.sum::<f32>()
    }

    #[target_feature(enable = "avx2,fma")]
    fn add_square(x: &[f32; 8], y: &[f32; 8], total: __m256) -> __m256 {
        let difference = _mm256_sub_ps(load(x), load(y));
        _mm256_fmadd_ps(difference, difference, total)
    }

    #[target_feature(enable = "avx2,fma")]
    unsafe fn sum(parts: [__m256; SUMS]) -> f32 {
        let mut total = parts[0];
        for part in &parts[1..] {
            total = _mm256_add_ps(total, *part);
        }
        let mut lanes = [0f32; 8];
        _mm256_storeu_ps(lanes.as_mut_ptr(), total);
        lanes.iter().sum()
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn wide_distances_match_plain_arithmetic() {
            if !is_x86_feature_detected!("avx2") || !is_x86_feature_detected!("fma") {
                return;
            }
            for length in [1, 7, 8, 15, 17, 63, 64, 65, 127, 200, 384, 1000] {
                let vector = |seed: usize| {
                    (0..length)
                        .map(|i| ((i * 37 + seed * 101) % 211) as f32 / 105.0 - 1.0)
                        .collect::<Vec<_>>()
                };
                let (a, b) = (vector(1), vector(2));
                let dot = |a: &[f32], b: &[f32]| {
                    a.iter().zip(b).map(|(x, y)| (x * y) as f64).sum::<f64>()
                };
                let unit = |a: &[f32]| {
                    let length = dot(a, a).sqrt() as f32;
                    a.iter().map(|x| x / length).collect::<Vec<_>>()
                };
                let cosine_plain = 1.0 - dot(&a, &b) / (dot(&a, &a) * dot(&b, &b)).sqrt();
                let l2_plain = dot(&a, &a) + dot(&b, &b) - 2.0 * dot(&a, &b);
                // SAFETY: the processor was checked above.
                unsafe {
                    assert!(
                        (unit_cosine(&unit(&a), &unit(&b)) as f64 - cosine_plain).abs() < 1e-5,
                        "{length}"
                    );
                    let l2 = squared_l2(&a, &b) as f64;
                    assert!((l2 - l2_plain).abs() < 1e-4 * (1.0 + l2_plain), "{length}");
                }
            }
        }
    }
}
