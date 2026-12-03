//! Pure string / number / color parsers and ArkUI enum conversions migrated
//! from `libohos_render/utils`.
//!
//! Each module names the C++ source it replaces. The ArkUI enum values are
//! spelled out as `i32` constants (`arkui_enum`), never pulled from bindgen.
//!
//! The C++ code is treated as the specification, including its quirks. The
//! places where C++ would throw (`std::stoi`, `std::stoul`, ...) or read an
//! uninitialised value are documented on the Rust function that replaces it.
#![forbid(unsafe_code)]

mod arkui_enum;
mod color;
mod convert;
mod cppnum;
mod gradient;
mod string;
mod transform;

pub use color::Color;
pub use arkui_enum::*;
pub use convert::{
    ascii_to_utf16, ascii_to_utf16_bytes, convert_double_to_string, convert_split,
    convert_to_float, convert_to_hex_color, convert_to_hex_color_with, to_argb,
};
pub use gradient::{
    LinearGradient, LINEAR_GRADIENT_DIRECTION_BOTTOM, LINEAR_GRADIENT_DIRECTION_CUSTOM,
    LINEAR_GRADIENT_DIRECTION_LEFT, LINEAR_GRADIENT_DIRECTION_LEFT_BOTTOM,
    LINEAR_GRADIENT_DIRECTION_LEFT_TOP, LINEAR_GRADIENT_DIRECTION_NONE,
    LINEAR_GRADIENT_DIRECTION_RIGHT, LINEAR_GRADIENT_DIRECTION_RIGHT_BOTTOM,
    LINEAR_GRADIENT_DIRECTION_RIGHT_TOP, LINEAR_GRADIENT_DIRECTION_TOP,
};
pub use string::{is_equal, is_equal2, split_string, split_string_view};
pub use transform::{multiply_matrices, TransformParser};
