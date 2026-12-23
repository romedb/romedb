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
            x86::cosine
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

    /// Like the graph library: 1 if one vector is zero, and 0 if both are.
    #[target_feature(enable = "avx2,fma")]
    pub(super) unsafe fn cosine(a: &[f32], b: &[f32]) -> f32 {
        let mut dot = [_mm256_setzero_ps(); 2];
        let mut a_squares = [_mm256_setzero_ps(); 2];
        let mut b_squares = [_mm256_setzero_ps(); 2];
        let (a_blocks, a_rest) = a.split_at(a.len() / 16 * 16);
        let (b_blocks, b_rest) = b.split_at(a_blocks.len());
        for (a, b) in a_blocks.chunks_exact(16).zip(b_blocks.chunks_exact(16)) {
            for half in 0..2 {
                let x = _mm256_loadu_ps(a[half * 8..].as_ptr());
                let y = _mm256_loadu_ps(b[half * 8..].as_ptr());
                dot[half] = _mm256_fmadd_ps(x, y, dot[half]);
                a_squares[half] = _mm256_fmadd_ps(x, x, a_squares[half]);
                b_squares[half] = _mm256_fmadd_ps(y, y, b_squares[half]);
            }
        }
        let (mut dot, mut a_squares, mut b_squares) = (sum(dot), sum(a_squares), sum(b_squares));
        for (x, y) in a_rest.iter().zip(b_rest) {
            dot += x * y;
            a_squares += x * x;
            b_squares += y * y;
        }
        match (a_squares == 0.0, b_squares == 0.0) {
            (true, true) => 0.0,
            (false, false) => 1.0 - dot / (a_squares.sqrt() * b_squares.sqrt()),
            _ => 1.0,
        }
    }

    #[target_feature(enable = "avx2,fma")]
    pub(super) unsafe fn squared_l2(a: &[f32], b: &[f32]) -> f32 {
        let mut squares = [_mm256_setzero_ps(); 2];
        let (a_blocks, a_rest) = a.split_at(a.len() / 16 * 16);
        let (b_blocks, b_rest) = b.split_at(a_blocks.len());
        for (a, b) in a_blocks.chunks_exact(16).zip(b_blocks.chunks_exact(16)) {
            for half in 0..2 {
                let x = _mm256_loadu_ps(a[half * 8..].as_ptr());
                let y = _mm256_loadu_ps(b[half * 8..].as_ptr());
                let difference = _mm256_sub_ps(x, y);
                squares[half] = _mm256_fmadd_ps(difference, difference, squares[half]);
            }
        }
        let rest = a_rest.iter().zip(b_rest).map(|(x, y)| (x - y) * (x - y));
        sum(squares) + rest.sum::<f32>()
    }

    #[target_feature(enable = "avx2,fma")]
    unsafe fn sum(parts: [__m256; 2]) -> f32 {
        let mut lanes = [0f32; 8];
        _mm256_storeu_ps(lanes.as_mut_ptr(), _mm256_add_ps(parts[0], parts[1]));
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
            for length in [1, 7, 8, 15, 16, 17, 31, 33, 384, 1000] {
                let vector = |seed: usize| {
                    (0..length)
                        .map(|i| ((i * 37 + seed * 101) % 211) as f32 / 105.0 - 1.0)
                        .collect::<Vec<_>>()
                };
                let (a, b, zero) = (vector(1), vector(2), vec![0.0; length]);
                let dot = |a: &[f32], b: &[f32]| {
                    a.iter().zip(b).map(|(x, y)| (x * y) as f64).sum::<f64>()
                };
                let cosine_plain = 1.0 - dot(&a, &b) / (dot(&a, &a) * dot(&b, &b)).sqrt();
                let l2_plain = dot(&a, &a) + dot(&b, &b) - 2.0 * dot(&a, &b);
                // SAFETY: the processor was checked above.
                unsafe {
                    assert!(
                        (cosine(&a, &b) as f64 - cosine_plain).abs() < 1e-5,
                        "{length}"
                    );
                    let l2 = squared_l2(&a, &b) as f64;
                    assert!((l2 - l2_plain).abs() < 1e-4 * (1.0 + l2_plain), "{length}");
                    assert_eq!(cosine(&a, &zero), 1.0);
                    assert_eq!(cosine(&zero, &zero), 0.0);
                }
            }
        }
    }
}
