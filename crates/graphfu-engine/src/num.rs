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

/// Math that gives the same bits on every platform; `std` defers to the system library, and
/// a last-bit difference there can change which layout wins.
pub(crate) trait Portable: Copy {
    fn det_ln(self) -> Self;
    fn det_sin(self) -> Self;
    fn det_cos(self) -> Self;
    fn det_acos(self) -> Self;
    fn det_hypot(self, other: Self) -> Self;
    fn det_atan2(self, other: Self) -> Self;
}

impl Portable for f64 {
    fn det_ln(self) -> Self {
        libm::log(self)
    }
    fn det_sin(self) -> Self {
        libm::sin(self)
    }
    fn det_cos(self) -> Self {
        libm::cos(self)
    }
    fn det_acos(self) -> Self {
        libm::acos(self)
    }
    fn det_hypot(self, other: Self) -> Self {
        hypot(self, other)
    }
    fn det_atan2(self, other: Self) -> Self {
        libm::atan2(self, other)
    }
}

/// The corrected square root of glibc's `hypot`, using only exactly rounded operations; valid
/// for the magnitudes a canvas has, where the squares neither overflow nor underflow.
fn hypot(x: f64, y: f64) -> f64 {
    let (long, short) = (x.abs().max(y.abs()), x.abs().min(y.abs()));
    if short <= long * (f64::EPSILON / 4.0) {
        return long + short;
    }
    let root = (long * long + short * short).sqrt();
    let (t1, t2) = if root <= 2.0 * short {
        let delta = root - short;
        (
            long * (2.0 * delta - long),
            (delta - 2.0 * (long - short)) * delta,
        )
    } else {
        let delta = root - long;
        (
            2.0 * delta * (long - 2.0 * short),
            (4.0 * delta - short) * short + delta * delta,
        )
    };
    root - (t1 + t2) / (2.0 * root)
}
