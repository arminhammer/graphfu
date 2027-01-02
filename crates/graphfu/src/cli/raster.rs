//! PNG output: a still drawing, or an animated PNG (APNG) made from frames of the animation.
//!
//! Frames are drawn with resvg. Each frame after the first stores only the rectangle that
//! changed, with unchanged pixels left transparent where it can, so a diagram where a few
//! edges flow stays small.

use graphfu_engine::num::Cast as _;

use anyhow::{Context as _, Result, bail};
use resvg::{tiny_skia, usvg};

/// Sans-serif families tried, in order, for text that asks for `sans-serif`.
const SANS: &[&str] = &[
    "Inter",
    "Liberation Sans",
    "DejaVu Sans",
    "Noto Sans",
    "Arial",
    "Helvetica",
];
/// Monospace families tried, in order, for text that asks for `monospace`.
const MONO: &[&str] = &[
    "Liberation Mono",
    "DejaVu Sans Mono",
    "Noto Sans Mono",
    "Menlo",
    "Courier New",
];

/// Draws SVG documents with the system's fonts.
pub(crate) struct Rasterizer {
    fonts: usvg::FontdbResolver,
    scale: f32,
}

/// One drawn frame: straight (not premultiplied) RGBA rows.
#[derive(PartialEq, Eq)]
struct Image {
    width: u32,
    height: u32,
    rgba: Vec<u8>,
}

impl Rasterizer {
    /// A rasterizer drawing at `scale` pixels per SVG unit.
    pub(crate) fn new(scale: f32) -> Result<Self> {
        if !(scale.is_finite() && scale > 0.0) {
            bail!("--scale must be a positive number");
        }
        let mut db = usvg::fontdb::Database::new();
        db.load_system_fonts();
        let first = |names: &[&str]| {
            names
                .iter()
                .find(|name| {
                    db.faces()
                        .any(|face| face.families.iter().any(|(family, _)| family == *name))
                })
                .map(|name| (*name).to_owned())
        };
        let (sans, mono) = (first(SANS), first(MONO));
        if let Some(name) = sans {
            db.set_sans_serif_family(name);
        }
        if let Some(name) = mono {
            db.set_monospace_family(name);
        }
        let fonts = usvg::FontdbResolver::new(move || db);
        Ok(Self { fonts, scale })
    }

    fn draw(&self, svg: &str) -> Result<Image> {
        let resolvers = usvg::Resolvers {
            font: &self.fonts,
            ..usvg::Resolvers::default()
        };
        let tree = usvg::Tree::from_str(svg, &usvg::Options::default(), &resolvers)
            .context("reading the drawn SVG")?;
        let size = tree
            .size()
            .to_int_size()
            .scale_by(self.scale)
            .context("empty drawing")?;
        let mut pixmap = tiny_skia::Pixmap::new(size.width(), size.height())
            .context("the drawing is too large to rasterize")?;
        resvg::render(
            &tree,
            tiny_skia::Transform::from_scale(self.scale, self.scale),
            &mut pixmap.as_mut(),
        );
        let rgba = pixmap
            .pixels()
            .iter()
            .flat_map(|p| {
                let c = p.demultiply();
                [c.red(), c.green(), c.blue(), c.alpha()]
            })
            .collect();
        Ok(Image {
            width: size.width(),
            height: size.height(),
            rgba,
        })
    }

    /// Every frame drawn, using every core.
    fn draw_all(&self, frames: &[String]) -> Result<Vec<Image>> {
        let threads = std::thread::available_parallelism().map_or(1, usize::from);
        let chunk = frames.len().div_ceil(threads).max(1);
        std::thread::scope(|scope| {
            let workers: Vec<_> = frames
                .chunks(chunk)
                .map(|part| {
                    scope.spawn(move || {
                        part.iter()
                            .map(|svg| self.draw(svg))
                            .collect::<Result<Vec<_>>>()
                    })
                })
                .collect();
            let mut images = Vec::with_capacity(frames.len());
            for worker in workers {
                let part = worker
                    .join()
                    .map_err(|_panic| anyhow::anyhow!("a frame failed to draw"))??;
                images.extend(part);
            }
            Ok(images)
        })
    }

    /// `svg` as a PNG.
    pub(crate) fn png(&self, svg: &str) -> Result<Vec<u8>> {
        let image = self.draw(svg)?;
        let mut out = Vec::new();
        let mut writer = encoder(&mut out, &image).write_header()?;
        writer.write_image_data(&image.rgba)?;
        writer.finish()?;
        Ok(out)
    }

    /// `frames`, shown `fps` per second and looping forever, as an animated PNG. Frames that
    /// look alike are shown once for longer; when all of them do, the result is a plain PNG.
    pub(crate) fn apng(&self, frames: &[String], fps: u16) -> Result<Vec<u8>> {
        let Some(first) = frames.first() else {
            bail!("no frames to draw");
        };
        if frames.iter().all(|f| f == first) {
            return self.png(first);
        }
        // Each distinct frame, with how many frame times it stays up.
        let mut shown: Vec<(Image, u16)> = Vec::new();
        for image in self.draw_all(frames)? {
            match shown.last_mut() {
                Some((last, n)) if *last == image => *n = n.saturating_add(1),
                _ => shown.push((image, 1)),
            }
        }
        if shown.len() > 1 && shown.first().map(|(i, _)| i) == shown.last().map(|(i, _)| i) {
            // The loop ends where it starts: show the two as one.
            if let Some((_, n)) = shown.pop()
                && let Some((_, first)) = shown.first_mut()
            {
                *first = first.saturating_add(n);
            }
        }
        if shown.len() == 1 {
            return self.png(first);
        }
        let Some((first_image, _)) = shown.first() else {
            bail!("no frames to draw");
        };
        let mut out = Vec::new();
        let mut enc = encoder(&mut out, first_image);
        enc.set_animated(u32::try_from(shown.len())?, 0)?;
        let mut writer = enc.write_header()?;
        let mut previous: Option<&Image> = None;
        for (image, n) in &shown {
            writer.set_frame_delay(*n, fps)?;
            match previous {
                None => writer.write_image_data(&image.rgba)?,
                Some(previous) => {
                    let patch = Patch::between(previous, image)?;
                    writer.reset_frame_position()?;
                    writer.set_frame_dimension(patch.width, patch.height)?;
                    writer.set_frame_position(patch.x, patch.y)?;
                    writer.set_blend_op(patch.blend)?;
                    writer.set_dispose_op(png::DisposeOp::None)?;
                    writer.write_image_data(&patch.rgba)?;
                }
            }
            previous = Some(image);
        }
        writer.finish()?;
        Ok(out)
    }
}

fn encoder<'a>(out: &'a mut Vec<u8>, image: &Image) -> png::Encoder<'a, &'a mut Vec<u8>> {
    let mut enc = png::Encoder::new(out, image.width, image.height);
    enc.set_color(png::ColorType::Rgba);
    enc.set_depth(png::BitDepth::Eight);
    enc.set_compression(png::Compression::High);
    enc
}

/// The part of a frame that differs from the one before it.
struct Patch {
    x: u32,
    y: u32,
    width: u32,
    height: u32,
    blend: png::BlendOp,
    rgba: Vec<u8>,
}

impl Patch {
    /// The smallest rectangle covering every pixel that changes from `before` to `after`.
    /// When every changed pixel is opaque, unchanged ones inside it are left transparent and
    /// blended over the previous frame, which compresses far better.
    fn between(before: &Image, after: &Image) -> Result<Self> {
        let row_len = after.width.to_usize().saturating_mul(4);
        let rows = || {
            before
                .rgba
                .chunks_exact(row_len)
                .zip(after.rgba.chunks_exact(row_len))
        };
        let (mut x0, mut y0, mut x1, mut y1) = (usize::MAX, usize::MAX, 0, 0);
        let mut opaque = true;
        for (y, (old, new)) in rows().enumerate() {
            for (x, (p, q)) in old
                .as_chunks::<4>()
                .0
                .iter()
                .zip(new.as_chunks::<4>().0)
                .enumerate()
            {
                if p != q {
                    x0 = x0.min(x);
                    y0 = y0.min(y);
                    x1 = x1.max(x);
                    y1 = y1.max(y);
                    opaque &= q[3] == 255;
                }
            }
        }
        if x0 == usize::MAX {
            // Nothing changed: repaint one pixel.
            (x0, y0, x1, y1) = (0, 0, 0, 0);
        }
        let (width, height) = (
            x1.saturating_sub(x0).saturating_add(1),
            y1.saturating_sub(y0).saturating_add(1),
        );
        let mut rgba = Vec::with_capacity(width.saturating_mul(height).saturating_mul(4));
        for (old, new) in rows().skip(y0).take(height) {
            let pixels = old.as_chunks::<4>().0.iter().zip(new.as_chunks::<4>().0);
            for (p, q) in pixels.skip(x0).take(width) {
                if opaque && p == q {
                    rgba.extend_from_slice(&[0, 0, 0, 0]);
                } else {
                    rgba.extend_from_slice(q);
                }
            }
        }
        Ok(Self {
            x: u32::try_from(x0)?,
            y: u32::try_from(y0)?,
            width: u32::try_from(width)?,
            height: u32::try_from(height)?,
            blend: if opaque {
                png::BlendOp::Over
            } else {
                png::BlendOp::Source
            },
            rgba,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn frame(x: u32) -> String {
        format!(
            r##"<svg xmlns="http://www.w3.org/2000/svg" width="40" height="20"><rect width="40" height="20" fill="#fff"/><rect x="{x}" y="5" width="4" height="4" fill="#e53935"/></svg>"##
        )
    }

    fn decode(bytes: &[u8]) -> png::Reader<std::io::Cursor<&[u8]>> {
        png::Decoder::new(std::io::Cursor::new(bytes))
            .read_info()
            .unwrap()
    }

    #[test]
    fn moving_frames_make_a_looping_apng_of_small_patches() {
        let raster = Rasterizer::new(1.0).unwrap();
        // Frames 0 and 1 look alike, so they become one frame shown twice as long.
        let frames = [frame(2), frame(2), frame(10), frame(20)];
        let bytes = raster.apng(&frames, 10).unwrap();
        let reader = decode(&bytes);
        let info = reader.info();
        let actl = info.animation_control.unwrap();
        assert_eq!((actl.num_frames, actl.num_plays), (3, 0));
        let first = info.frame_control.unwrap();
        assert_eq!((first.delay_num, first.delay_den), (2, 10));
        assert_eq!((first.width, first.height), (40, 20));
        // Later frames only repaint where the square was and is.
        let mut reader = reader;
        let mut buf = vec![0; reader.output_buffer_size().unwrap()];
        reader.next_frame(&mut buf).unwrap();
        reader.next_frame(&mut buf).unwrap();
        let patch = reader.info().frame_control.unwrap();
        assert_eq!((patch.x_offset, patch.y_offset), (2, 5));
        assert_eq!((patch.width, patch.height), (12, 4));
        assert_eq!(patch.blend_op, png::BlendOp::Over);
    }

    #[test]
    fn frames_that_never_change_make_a_still_png_and_loops_fold() {
        let raster = Rasterizer::new(1.0).unwrap();
        let bytes = raster.apng(&[frame(2), frame(2)], 10).unwrap();
        assert!(decode(&bytes).info().animation_control.is_none());
        // A loop that ends where it started has nothing in between to show either.
        let bytes = raster.apng(&[frame(2), frame(9), frame(2)], 10).unwrap();
        assert_eq!(
            decode(&bytes).info().animation_control.unwrap().num_frames,
            2
        );
    }
}
