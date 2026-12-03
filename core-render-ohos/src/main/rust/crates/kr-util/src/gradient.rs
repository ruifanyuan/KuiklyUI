//! Port of `utils/KRLinearGradientParser.h` / `.cpp`.
//!
//! The `OH_Drawing_Point` accessors are exposed as plain `(x, y)` tuples.

use crate::convert::{convert_split, convert_to_float, convert_to_hex_color_with, ColorAdapter};
use crate::cppnum::stoi;

// Numeric values of `ArkUI_LinearGradientDirection` (arkui/native_type.h).
pub const LINEAR_GRADIENT_DIRECTION_LEFT: i32 = 0;
pub const LINEAR_GRADIENT_DIRECTION_TOP: i32 = 1;
pub const LINEAR_GRADIENT_DIRECTION_RIGHT: i32 = 2;
pub const LINEAR_GRADIENT_DIRECTION_BOTTOM: i32 = 3;
pub const LINEAR_GRADIENT_DIRECTION_LEFT_TOP: i32 = 4;
pub const LINEAR_GRADIENT_DIRECTION_LEFT_BOTTOM: i32 = 5;
pub const LINEAR_GRADIENT_DIRECTION_RIGHT_TOP: i32 = 6;
pub const LINEAR_GRADIENT_DIRECTION_RIGHT_BOTTOM: i32 = 7;
pub const LINEAR_GRADIENT_DIRECTION_NONE: i32 = 8;
pub const LINEAR_GRADIENT_DIRECTION_CUSTOM: i32 = 9;

/// Port of `KRLinearGradientParser`.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct LinearGradient {
    direction: i32,
    colors: Vec<u32>,
    locations: Vec<f32>,
}

impl LinearGradient {
    /// An empty gradient (direction 0, no stops).
    pub fn new() -> Self {
        Self::default()
    }

    /// Port of `ParseFromCssLinearGradient`.
    ///
    /// Expected DSL form: `linear-gradient(<direction>,<color> <location>,...)`
    /// where `direction` is a DSL index 0..7 (see [`Self::ark_ui_direction`]).
    ///
    /// Quirks kept from C++:
    ///
    /// - only a string starting exactly with `linear-gradient(` is accepted;
    ///   on failure the previous stops are left untouched;
    /// - the last character is dropped unconditionally (the closing paren);
    /// - a stop needs at least `<color> <location>` tokens; stops without a
    ///   location are skipped silently;
    /// - stops are split on every space, so a leading space makes the colour
    ///   token empty and the colour 0;
    /// - colours go through `ConvertToHexColor`, which without a host adapter
    ///   only understands decimal integers (`"#FF0000"` becomes 0).
    ///
    /// Divergence: when the direction is not numeric C++ throws out of
    /// `std::stoi`; this returns `false` and leaves the state untouched. A
    /// non-numeric location is treated as 0 instead of throwing.
    pub fn parse_from_css_linear_gradient(&mut self, css_gradient: &str) -> bool {
        self.parse_from_css_linear_gradient_with(css_gradient, None)
    }

    /// [`Self::parse_from_css_linear_gradient`] with the host colour adapter
    /// used by `ConvertToHexColor`.
    pub fn parse_from_css_linear_gradient_with(
        &mut self,
        css_gradient: &str,
        color_adapter: Option<ColorAdapter<'_>>,
    ) -> bool {
        let Some(rest) = css_gradient.strip_prefix("linear-gradient(") else {
            return false;
        };
        let body = rest.get(..rest.len().saturating_sub(1)).unwrap_or("");
        let splits = convert_split(body, ",");
        let Some(direction) = stoi(&splits[0]) else {
            return false;
        };
        self.direction = direction;

        self.colors.clear();
        self.locations.clear();

        for stop in &splits[1..] {
            let color_and_stop = convert_split(stop, " ");
            if color_and_stop.len() >= 2 {
                self.colors
                    .push(convert_to_hex_color_with(&color_and_stop[0], color_adapter));
                self.locations.push(convert_to_float(&color_and_stop[1]));
            }
        }

        true
    }

    /// Convenience wrapper: parse into a fresh gradient, `None` on failure.
    pub fn parse_css(css_gradient: &str) -> Option<LinearGradient> {
        let mut gradient = LinearGradient::new();
        gradient
            .parse_from_css_linear_gradient(css_gradient)
            .then_some(gradient)
    }

    /// Raw DSL direction as written in the CSS string (0..7, or whatever
    /// `std::stoi` made of it).
    pub fn direction(&self) -> i32 {
        self.direction
    }

    /// `0xAARRGGBB` stop colours.
    pub fn colors(&self) -> &[u32] {
        &self.colors
    }

    /// Stop locations as parsed (normally 0..1).
    pub fn locations(&self) -> &[f32] {
        &self.locations
    }

    /// Port of `GetArkUIDirection`: maps the DSL direction onto
    /// `ArkUI_LinearGradientDirection`; anything outside 0..7 becomes
    /// `LINEAR_GRADIENT_DIRECTION_NONE` (8).
    pub fn ark_ui_direction(&self) -> i32 {
        Self::ark_ui_direction_for(self.direction)
    }

    /// [`Self::ark_ui_direction`] for an explicit DSL direction index
    /// (bridge entry point for `KRLinearGradientParser::GetArkUIDirection`).
    pub fn ark_ui_direction_for(direction: i32) -> i32 {
        match direction {
            0 => LINEAR_GRADIENT_DIRECTION_TOP,
            1 => LINEAR_GRADIENT_DIRECTION_BOTTOM,
            2 => LINEAR_GRADIENT_DIRECTION_LEFT,
            3 => LINEAR_GRADIENT_DIRECTION_RIGHT,
            4 => LINEAR_GRADIENT_DIRECTION_LEFT_TOP,
            5 => LINEAR_GRADIENT_DIRECTION_RIGHT_TOP,
            6 => LINEAR_GRADIENT_DIRECTION_LEFT_BOTTOM,
            7 => LINEAR_GRADIENT_DIRECTION_RIGHT_BOTTOM,
            _ => LINEAR_GRADIENT_DIRECTION_NONE,
        }
    }

    /// Port of `GetStartPoint(width, height)`.
    pub fn start_point(&self, width: f64, height: f64) -> (f64, f64) {
        match self.ark_ui_direction() {
            LINEAR_GRADIENT_DIRECTION_LEFT => (width, 0.0),
            LINEAR_GRADIENT_DIRECTION_TOP => (0.0, height),
            LINEAR_GRADIENT_DIRECTION_RIGHT => (0.0, 0.0),
            LINEAR_GRADIENT_DIRECTION_BOTTOM => (0.0, 0.0),
            LINEAR_GRADIENT_DIRECTION_LEFT_TOP => (width, height),
            LINEAR_GRADIENT_DIRECTION_LEFT_BOTTOM => (width, 0.0),
            LINEAR_GRADIENT_DIRECTION_RIGHT_TOP => (0.0, height),
            _ => (0.0, 0.0),
        }
    }

    /// Port of `GetEndPoint(width, height)`.
    pub fn end_point(&self, width: f64, height: f64) -> (f64, f64) {
        match self.ark_ui_direction() {
            LINEAR_GRADIENT_DIRECTION_LEFT | LINEAR_GRADIENT_DIRECTION_TOP => (0.0, 0.0),
            LINEAR_GRADIENT_DIRECTION_RIGHT => (width, 0.0),
            LINEAR_GRADIENT_DIRECTION_BOTTOM => (0.0, height),
            LINEAR_GRADIENT_DIRECTION_LEFT_TOP => (0.0, 0.0),
            LINEAR_GRADIENT_DIRECTION_LEFT_BOTTOM => (0.0, height),
            LINEAR_GRADIENT_DIRECTION_RIGHT_TOP => (width, 0.0),
            LINEAR_GRADIENT_DIRECTION_RIGHT_BOTTOM => (width, height),
            _ => (0.0, 0.0),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const W: f64 = 100.0;
    const H: f64 = 50.0;

    fn gradient(direction: i32) -> LinearGradient {
        let mut g = LinearGradient::new();
        assert!(g.parse_from_css_linear_gradient(&format!(
            "linear-gradient({direction},255 0,65280 1)"
        )));
        g
    }

    #[test]
    fn parses_stops_in_decimal() {
        let g = gradient(2);
        assert_eq!(g.direction(), 2);
        assert_eq!(g.colors(), &[255, 65280]);
        assert_eq!(g.locations(), &[0.0, 1.0]);
        assert_eq!(g.ark_ui_direction(), LINEAR_GRADIENT_DIRECTION_LEFT);
    }

    #[test]
    fn hex_colors_need_the_host_adapter() {
        let css = "linear-gradient(2,#FFFF0000 0,#FF00FF00 0.5)";
        let g = LinearGradient::parse_css(css).unwrap();
        // Without an adapter ConvertToHexColor falls back to std::stol -> 0.
        assert_eq!(g.colors(), &[0, 0]);
        assert_eq!(g.locations(), &[0.0, 0.5]);

        let parse = |s: &str| match s {
            "#FFFF0000" => Some(0xffff_0000),
            "#FF00FF00" => Some(0xff00_ff00),
            _ => None,
        };
        let mut g = LinearGradient::new();
        assert!(g.parse_from_css_linear_gradient_with(css, Some(&parse)));
        assert_eq!(g.colors(), &[0xffff_0000, 0xff00_ff00]);
    }

    #[test]
    fn requires_linear_gradient_prefix_and_numeric_direction() {
        let mut g = LinearGradient::new();
        assert!(!g.parse_from_css_linear_gradient("linear-gradient"));
        assert!(!g.parse_from_css_linear_gradient(" linear-gradient(2,1 0)"));
        assert!(!g.parse_from_css_linear_gradient("Linear-gradient(2,1 0)"));
        // std::stoi would throw; Rust reports failure and keeps old state.
        assert!(!g.parse_from_css_linear_gradient("linear-gradient(x,1 0)"));
        assert!(!g.parse_from_css_linear_gradient("linear-gradient("));
        assert_eq!(g, LinearGradient::new());
    }

    #[test]
    fn stop_quirks() {
        // Stops without a location are skipped.
        let g = LinearGradient::parse_css("linear-gradient(2,255 0,256)").unwrap();
        assert_eq!(g.colors(), &[255]);
        assert_eq!(g.locations(), &[0.0]);

        // Extra tokens after the location are ignored.
        let g = LinearGradient::parse_css("linear-gradient(2,255 0.25 junk)").unwrap();
        assert_eq!(g.colors(), &[255]);
        assert_eq!(g.locations(), &[0.25]);

        // A leading space makes the colour token empty -> 0; the location
        // then reads the colour text.
        let g = LinearGradient::parse_css("linear-gradient(2, 255 0)").unwrap();
        assert_eq!(g.colors(), &[0]);
        assert_eq!(g.locations(), &[255.0]);

        // Non-numeric location becomes 0.
        let g = LinearGradient::parse_css("linear-gradient(2,255 x)").unwrap();
        assert_eq!(g.locations(), &[0.0]);

        // Re-parsing replaces previous stops.
        let mut g = gradient(2);
        assert!(g.parse_from_css_linear_gradient("linear-gradient(0,1 0)"));
        assert_eq!(g.colors(), &[1]);
        assert_eq!(g.direction(), 0);
    }

    #[test]
    fn direction_mapping_and_end_points() {
        type Case = (i32, i32, (f64, f64), (f64, f64));
        let cases: [Case; 10] = [
            // (dsl, arkui, start, end)
            (0, 1, (0.0, H), (0.0, 0.0)),    // top
            (1, 3, (0.0, 0.0), (0.0, H)),    // bottom
            (2, 0, (W, 0.0), (0.0, 0.0)),    // left
            (3, 2, (0.0, 0.0), (W, 0.0)),    // right
            (4, 4, (W, H), (0.0, 0.0)),      // left top
            (5, 6, (0.0, H), (W, 0.0)),      // right top
            (6, 5, (W, 0.0), (0.0, H)),      // left bottom
            (7, 7, (0.0, 0.0), (W, H)),      // right bottom
            (8, 8, (0.0, 0.0), (0.0, 0.0)),  // none
            (-1, 8, (0.0, 0.0), (0.0, 0.0)), // none
        ];
        for (dsl, arkui, start, end) in cases {
            let g = gradient(dsl);
            assert_eq!(g.ark_ui_direction(), arkui, "dsl {dsl}");
            assert_eq!(g.start_point(W, H), start, "start dsl {dsl}");
            assert_eq!(g.end_point(W, H), end, "end dsl {dsl}");
        }
        assert_eq!(LINEAR_GRADIENT_DIRECTION_CUSTOM, 9);
    }
}
