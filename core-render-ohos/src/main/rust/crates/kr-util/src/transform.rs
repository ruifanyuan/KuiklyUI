//! Port of `utils/KRTransformParser.h` / `.cpp`.
//!
//! # Units
//!
//! The C++ parser never scales by density; every number is used exactly as the
//! DSL sent it:
//!
//! - translation: `vp` (device-independent pixels, as consumed by ArkUI);
//! - scale: unitless factor (`1` = no scale);
//! - anchor: normalised fraction of the node size (`0.5` = centre);
//! - rotation and skew: degrees, clockwise, converted with `deg * PI / 180`.
//!
//! # Matrix layout
//!
//! Column-major 4x4 in a `[f64; 16]`, identical to the C++
//! `std::array<double, 16>` (and to `OH_Drawing_Matrix`): element
//! `(row, col)` lives at `col * 4 + row`, translation at indices 12 and 13.

use std::f64::consts::PI;

use crate::convert::{convert_split, convert_to_float};

/// Column-major 4x4 matrix, same layout as the C++ `std::array<double, 16>`.
pub type Matrix = [f64; 16];

fn identity() -> Matrix {
    [
        1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0,
    ]
}

/// Port of `MultiplyMatrices`: `lhs * rhs` in column-major order.
pub fn multiply_matrices(lhs: &Matrix, rhs: &Matrix) -> Matrix {
    let mut result = [0.0; 16];
    for col in 0..4 {
        for row in 0..4 {
            // Same accumulation order as the C++ expression so results are
            // bit-for-bit identical (absent FMA contraction).
            result[col * 4 + row] = rhs[col * 4] * lhs[row]
                + rhs[col * 4 + 1] * lhs[4 + row]
                + rhs[col * 4 + 2] * lhs[8 + row]
                + rhs[col * 4 + 3] * lhs[12 + row];
        }
    }
    result
}

/// Port of `KRTransformParser`.
#[derive(Clone, Debug, PartialEq)]
pub struct TransformParser {
    /// Normalised anchor x, default `0.5`.
    pub anchor_x: f64,
    /// Normalised anchor y, default `0.5`.
    pub anchor_y: f64,
    /// Translation x in vp, default `0`.
    pub translation_x: f64,
    /// Translation y in vp, default `0`.
    pub translation_y: f64,
    /// Rotation around z in degrees, default `0`.
    pub rotate_angle: f64,
    /// Rotation around x in degrees, default `0`.
    pub rotate_x_angle: f64,
    /// Rotation around y in degrees, default `0`.
    pub rotate_y_angle: f64,
    /// Scale factor x, default `1`.
    pub scale_x: f64,
    /// Scale factor y, default `1`.
    pub scale_y: f64,
    /// Skew x in degrees, default `0`.
    pub skew_x: f64,
    /// Skew y in degrees, default `0`.
    pub skew_y: f64,
}

impl Default for TransformParser {
    fn default() -> Self {
        TransformParser {
            anchor_x: 0.5,
            anchor_y: 0.5,
            translation_x: 0.0,
            translation_y: 0.0,
            rotate_angle: 0.0,
            rotate_x_angle: 0.0,
            rotate_y_angle: 0.0,
            scale_x: 1.0,
            scale_y: 1.0,
            skew_x: 0.0,
            skew_y: 0.0,
        }
    }
}

impl TransformParser {
    /// A parser with the C++ defaults.
    pub fn new() -> Self {
        Self::default()
    }

    /// Port of `ParseFromCssTransform`.
    ///
    /// Expected DSL form:
    /// `rotate | scale_x scale_y | translate_x translate_y | anchor_x anchor_y | skew_x skew_y [| rotate_x rotate_y]`,
    /// separated by `|` and single spaces.
    ///
    /// Quirks kept from C++:
    ///
    /// - fewer than five `|` segments fails, but fields already parsed
    ///   (`rotate_angle`, `scale_*`, ...) stay modified;
    /// - each pair is split on every space, so `"1  1"` yields an empty middle
    ///   token and `scale_y` becomes 0;
    /// - non-numeric tokens become 0 (`ConvertToFloat`);
    /// - a sixth segment with fewer than two tokens keeps the previous
    ///   `rotate_x_angle` / `rotate_y_angle`; a missing sixth segment resets
    ///   them to 0.
    pub fn parse_from_css_transform(&mut self, css_transform: &str) -> bool {
        const ROTATE_INDEX: usize = 0;
        const SCALE_INDEX: usize = 1;
        const TRANSLATE_INDEX: usize = 2;
        const ANCHOR_INDEX: usize = 3;
        const SKEW_INDEX: usize = 4;
        const ROTATE_XY_INDEX: usize = 5;

        let splits = convert_split(css_transform, "|");
        if splits.len() < 5 {
            return false;
        }

        self.rotate_angle = convert_to_float(&splits[ROTATE_INDEX]) as f64;

        let scales = convert_split(&splits[SCALE_INDEX], " ");
        if scales.len() < 2 {
            return false;
        }
        self.scale_x = convert_to_float(&scales[0]) as f64;
        self.scale_y = convert_to_float(&scales[1]) as f64;

        let translates = convert_split(&splits[TRANSLATE_INDEX], " ");
        if translates.len() < 2 {
            return false;
        }
        self.translation_x = convert_to_float(&translates[0]) as f64;
        self.translation_y = convert_to_float(&translates[1]) as f64;

        let anchors = convert_split(&splits[ANCHOR_INDEX], " ");
        if anchors.len() < 2 {
            return false;
        }
        self.anchor_x = convert_to_float(&anchors[0]) as f64;
        self.anchor_y = convert_to_float(&anchors[1]) as f64;

        let skews = convert_split(&splits[SKEW_INDEX], " ");
        if skews.len() < 2 {
            return false;
        }
        self.skew_x = convert_to_float(&skews[0]) as f64;
        self.skew_y = convert_to_float(&skews[1]) as f64;

        if splits.len() > ROTATE_XY_INDEX {
            let rotate_xy = convert_split(&splits[ROTATE_XY_INDEX], " ");
            if rotate_xy.len() >= 2 {
                self.rotate_x_angle = convert_to_float(&rotate_xy[0]) as f64;
                self.rotate_y_angle = convert_to_float(&rotate_xy[1]) as f64;
            }
        } else {
            self.rotate_x_angle = 0.0;
            self.rotate_y_angle = 0.0;
        }

        true
    }

    /// Port of `GetMatrixWithNoRotate`: the current translation, scale and
    /// skew applied without rotation.
    pub fn matrix_with_no_rotate(&self) -> Matrix {
        Self::generate_transform_matrix(
            self.translation_x,
            self.translation_y,
            self.scale_x,
            self.scale_y,
            0.0,
            self.skew_x,
            self.skew_y,
        )
    }

    /// Port of `GenerateTransformMatrix`.
    ///
    /// Builds `T * S * R * K` (translate+scale matrix times rotation times
    /// skew). `rotate`, `skew_x` and `skew_y` are degrees.
    pub fn generate_transform_matrix(
        translate_x: f64,
        translate_y: f64,
        scale_x: f64,
        scale_y: f64,
        rotate: f64,
        skew_x: f64,
        skew_y: f64,
    ) -> Matrix {
        let mut scale_matrix = identity();
        let mut rotation_matrix = identity();
        let mut skew_matrix = identity();

        scale_matrix[12] = translate_x;
        scale_matrix[13] = translate_y;
        scale_matrix[0] *= scale_x;
        scale_matrix[5] *= scale_y;

        let radian = rotate * PI / 180.0;
        let cos_radian = radian.cos();
        let sin_radian = radian.sin();
        rotation_matrix[0] = cos_radian;
        rotation_matrix[1] = sin_radian;
        rotation_matrix[4] = -sin_radian;
        rotation_matrix[5] = cos_radian;

        let skew_x_radian = skew_x * PI / 180.0;
        let skew_y_radian = skew_y * PI / 180.0;
        skew_matrix[4] = skew_x_radian.tan();
        skew_matrix[1] = skew_y_radian.tan();

        let result_matrix = multiply_matrices(&scale_matrix, &rotation_matrix);
        multiply_matrices(&result_matrix, &skew_matrix)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn close(a: f64, b: f64) -> bool {
        (a - b).abs() < 1e-9
    }

    #[test]
    fn defaults_match_cpp() {
        let p = TransformParser::new();
        assert_eq!(p.anchor_x, 0.5);
        assert_eq!(p.anchor_y, 0.5);
        assert_eq!(p.scale_x, 1.0);
        assert_eq!(p.scale_y, 1.0);
        assert_eq!(p.matrix_with_no_rotate(), identity());
    }

    #[test]
    fn parses_full_transform() {
        let mut p = TransformParser::new();
        assert!(p.parse_from_css_transform("30|2 3|10 20|0 0|45 45|10 20"));
        assert_eq!(p.rotate_angle, 30.0);
        assert_eq!((p.scale_x, p.scale_y), (2.0, 3.0));
        assert_eq!((p.translation_x, p.translation_y), (10.0, 20.0));
        assert_eq!((p.anchor_x, p.anchor_y), (0.0, 0.0));
        assert_eq!((p.skew_x, p.skew_y), (45.0, 45.0));
        assert_eq!((p.rotate_x_angle, p.rotate_y_angle), (10.0, 20.0));

        // Rotation is deliberately ignored by matrix_with_no_rotate.
        let expected =
            TransformParser::generate_transform_matrix(10.0, 20.0, 2.0, 3.0, 0.0, 45.0, 45.0);
        assert_eq!(p.matrix_with_no_rotate(), expected);
    }

    #[test]
    fn too_few_segments_fails_but_keeps_partial_state() {
        let mut p = TransformParser::new();
        assert!(!p.parse_from_css_transform("1"));
        assert!(!p.parse_from_css_transform("0|1 1|0 0|0 0"));
        assert_eq!(p.scale_x, 1.0);
        assert_eq!(p.anchor_x, 0.5);

        // Fewer than five segments fail before anything is assigned.
        let mut p = TransformParser::new();
        assert!(!p.parse_from_css_transform("7|1"));
        assert_eq!(p.rotate_angle, 0.0);

        // rotate_angle is assigned before the scale check fails.
        assert!(!p.parse_from_css_transform("7|1|0 0|0 0|0 0"));
        assert_eq!(p.rotate_angle, 7.0);
        assert_eq!(p.scale_x, 1.0);
    }

    #[test]
    fn double_space_and_non_numeric_tokens_become_zero() {
        let mut p = TransformParser::new();
        assert!(p.parse_from_css_transform("0|1  1|0 0|0 0|0 0"));
        assert_eq!((p.scale_x, p.scale_y), (1.0, 0.0));

        let mut p = TransformParser::new();
        assert!(p.parse_from_css_transform("a|b c|d e|f g|h i"));
        assert_eq!(
            (
                p.rotate_angle,
                p.scale_x,
                p.translation_y,
                p.anchor_x,
                p.skew_y
            ),
            (0.0, 0.0, 0.0, 0.0, 0.0)
        );
    }

    #[test]
    fn rotate_xy_segment_quirks() {
        // Sixth segment with one token: previous values are kept.
        let mut p = TransformParser::new();
        p.rotate_x_angle = 99.0;
        p.rotate_y_angle = 98.0;
        assert!(p.parse_from_css_transform("0|1 1|0 0|0 0|0 0|7"));
        assert_eq!((p.rotate_x_angle, p.rotate_y_angle), (99.0, 98.0));

        // No sixth segment: both reset to 0.
        assert!(p.parse_from_css_transform("0|1 1|0 0|0 0|0 0"));
        assert_eq!((p.rotate_x_angle, p.rotate_y_angle), (0.0, 0.0));
    }

    #[test]
    fn generated_matrix_layout_and_rotation() {
        let m = TransformParser::generate_transform_matrix(10.0, 20.0, 2.0, 3.0, 0.0, 0.0, 0.0);
        assert_eq!(
            m,
            [2.0, 0.0, 0.0, 0.0, 0.0, 3.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 10.0, 20.0, 0.0, 1.0]
        );

        let r = TransformParser::generate_transform_matrix(0.0, 0.0, 1.0, 1.0, 90.0, 0.0, 0.0);
        assert!(close(r[0], 0.0));
        assert!(close(r[1], 1.0));
        assert!(close(r[4], -1.0));
        assert!(close(r[5], 0.0));

        let k = TransformParser::generate_transform_matrix(0.0, 0.0, 1.0, 1.0, 0.0, 45.0, 45.0);
        assert!(close(k[4], 1.0));
        assert!(close(k[1], 1.0));

        // Multiply order: T*S * R * K, translation untouched by rotation.
        let full = TransformParser::generate_transform_matrix(5.0, 6.0, 2.0, 2.0, 90.0, 45.0, 45.0);
        assert_eq!((full[12], full[13]), (5.0, 6.0));
        let manual = multiply_matrices(
            &multiply_matrices(
                &[
                    2.0, 0.0, 0.0, 0.0, 0.0, 2.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 5.0, 6.0, 0.0, 1.0,
                ],
                &r,
            ),
            &k,
        );
        assert_eq!(full, manual);
    }
}
