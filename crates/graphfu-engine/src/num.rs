//! The one place numbers are converted with `as`.

#![expect(
    clippy::as_conversions,
    clippy::cast_lossless,
    clippy::cast_possible_truncation,
    clippy::cast_possible_wrap,
    clippy::cast_precision_loss,
    clippy::cast_sign_loss,
    reason = "the documented behaviour of `as` is what callers ask for"
)]

/// `as` conversions by name. Float to integer saturates (NaN gives 0), integer to float
/// rounds, and integer to narrower integer wraps.
pub trait Cast: Copy {
    /// Converts to `f32`.
    fn to_f32(self) -> f32;
    /// Converts to `f64`.
    fn to_f64(self) -> f64;
    /// Converts to `u8`.
    fn to_u8(self) -> u8;
    /// Converts to `u32`.
    fn to_u32(self) -> u32;
    /// Converts to `u64`.
    fn to_u64(self) -> u64;
    /// Converts to `usize`.
    fn to_usize(self) -> usize;
    /// Converts to `i64`.
    fn to_i64(self) -> i64;
    /// Converts to `isize`.
    fn to_isize(self) -> isize;
}

macro_rules! cast {
    ($($from:ty),*) => {$(
        impl Cast for $from {
            fn to_f32(self) -> f32 { self as f32 }
            fn to_f64(self) -> f64 { self as f64 }
            fn to_u8(self) -> u8 { self as u8 }
            fn to_u32(self) -> u32 { self as u32 }
            fn to_u64(self) -> u64 { self as u64 }
            fn to_usize(self) -> usize { self as usize }
            fn to_i64(self) -> i64 { self as i64 }
            fn to_isize(self) -> isize { self as isize }
        }
    )*};
}

cast!(u8, u32, u64, usize, i64, isize, f32, f64);
