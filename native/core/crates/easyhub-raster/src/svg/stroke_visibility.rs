//! Visibility culling for transformed SVG strokes.
//!
//! Computes the exact spectral norm (largest singular value) of a 2x2 linear
//! transform to find the major semi-axis of a transformed circular stroke pen.

// WHY: Matches the 0.1 px curve-flattening tolerance (`CAIRO_TOLERANCE` in `svg.rs`):
// a transformed pen whose major semi-axis satisfies `4 * major <= 0.1` (effective
// stroke width <= 0.05 px in f64) collapses below a single rasterized vertex.
const COLLAPSE_TOLERANCE_PX: f64 = 0.1_f64;

/// Largest singular value (spectral norm) of the 2x2 linear transform `[[a, c], [b, d]]`.
///
/// Uses the closed-form Blinn / Golub-Van Loan identity:
/// `sigma_max = 0.5 * (hypot(a + d, b - c) + hypot(a - d, b + c))`,
/// which avoids catastrophic cancellation and intermediate overflow.
#[inline]
fn spectral_norm_2x2([a, b, c, d]: [f64; 4]) -> f64 {
    0.5 * ((a + d).hypot(b - c) + (a - d).hypot(b + c))
}

/// Returns `true` when the stroke pen transformed by `matrix = [a, b, c, d]`
/// collapses below the raster visibility threshold.
pub(super) fn stroke_is_empty(width: f64, matrix: [f64; 4]) -> bool {
    if !width.is_finite() || width <= 0.0 {
        return true;
    }
    let major_semi_axis = 0.5 * width * spectral_norm_2x2(matrix);
    !major_semi_axis.is_finite() || 4.0 * major_semi_axis <= COLLAPSE_TOLERANCE_PX
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pen_collapse_boundary_preserves_svg_float_widths() {
        assert!(stroke_is_empty(f64::from(0.049_f32), [1.0, 0.0, 0.0, 1.0]));
        assert!(!stroke_is_empty(f64::from(0.05_f32), [1.0, 0.0, 0.0, 1.0]));
        assert!(!stroke_is_empty(f64::from(0.06_f32), [1.0, 0.0, 0.0, 1.0]));
    }

    #[test]
    fn anisotropic_scale_uses_major_axis_not_determinant() {
        assert!(!stroke_is_empty(0.04, [2.0, 0.0, 0.0, 0.5]));
        assert!(stroke_is_empty(0.04, [1.0, 0.0, 0.0, 1.0]));
    }

    #[test]
    fn rotations_reflections_and_shears_match_spectral_norm() {
        assert!(!stroke_is_empty(f64::from(0.05_f32), [0.0, 1.0, -1.0, 0.0]));
        assert!(!stroke_is_empty(f64::from(0.05_f32), [1.0, 0.0, 0.0, -1.0]));
        // Shear `[[1, 2], [0, 1]]` has spectral norm `sqrt(3 + sqrt(8)) ~= 2.414`.
        assert!(!stroke_is_empty(0.03, [1.0, 0.0, 2.0, 1.0]));
    }

    #[test]
    fn degenerate_and_non_finite_inputs_collapse_fail_closed() {
        assert!(stroke_is_empty(0.0, [1.0, 0.0, 0.0, 1.0]));
        assert!(stroke_is_empty(-1.0, [1.0, 0.0, 0.0, 1.0]));
        assert!(stroke_is_empty(f64::NAN, [1.0, 0.0, 0.0, 1.0]));
        assert!(stroke_is_empty(1.0, [0.0, 0.0, 0.0, 0.0]));
        assert!(stroke_is_empty(1.0, [f64::NAN, 0.0, 0.0, 1.0]));
    }
}
