//! 16-bit RGBA pixel buffer with checked allocation, lossless EXIF/AVIF orientation
//! transforms, and anti-aliased box downsampling for thumbnails.

use rayon::prelude::*;
use thiserror::Error;

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum BufferError {
    #[error("invalid image buffer dimensions: {width}x{height}")]
    InvalidDimensions { width: u32, height: u32 },
    #[error("pixel slice length {actual} does not match expected {expected} ({width}x{height}x4)")]
    LengthMismatch {
        width: u32,
        height: u32,
        expected: usize,
        actual: usize,
    },
}

/// 8-bit RGB color helper.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct Rgb8 {
    pub r: u8,
    pub g: u8,
    pub b: u8,
}

impl Rgb8 {
    pub const fn new(r: u8, g: u8, b: u8) -> Self {
        Self { r, g, b }
    }
}

/// 16-bit RGBA pixel (`0..=65535` per channel, straight alpha).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct Rgba16 {
    pub r: u16,
    pub g: u16,
    pub b: u16,
    pub a: u16,
}

impl Rgba16 {
    pub const OPAQUE_BLACK: Self = Self {
        r: 0,
        g: 0,
        b: 0,
        a: u16::MAX,
    };

    pub const fn new(r: u16, g: u16, b: u16, a: u16) -> Self {
        Self { r, g, b, a }
    }

    #[inline]
    pub const fn from_u8(r: u8, g: u8, b: u8, a: u8) -> Self {
        Self {
            r: (r as u16) * 257,
            g: (g as u16) * 257,
            b: (b as u16) * 257,
            a: (a as u16) * 257,
        }
    }

    #[inline]
    pub fn to_u8(self) -> [u8; 4] {
        [
            ((u32::from(self.r) + 128) / 257) as u8,
            ((u32::from(self.g) + 128) / 257) as u8,
            ((u32::from(self.b) + 128) / 257) as u8,
            ((u32::from(self.a) + 128) / 257) as u8,
        ]
    }
}

/// Contiguous 16-bit RGBA image buffer (`width * height * 4` `u16` samples).
/// Matches OpenGL `GL_RGBA16` / `GL_UNSIGNED_SHORT` directly with zero conversion.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RgbaBuffer16 {
    pub width: u32,
    pub height: u32,
    /// Interleaved `R, G, B, A` samples of length `width * height * 4`.
    pub data: Vec<u16>,
}

impl RgbaBuffer16 {
    /// Maximum allowed pixel count per buffer allocation (256 megapixels).
    pub const MAX_PIXELS: usize = 256 * 1024 * 1024;

    pub fn new_solid(width: u32, height: u32, fill: Rgba16) -> Result<Self, BufferError> {
        let pixels = (width as usize)
            .checked_mul(height as usize)
            .ok_or(BufferError::InvalidDimensions { width, height })?;
        let total = pixels
            .checked_mul(4)
            .ok_or(BufferError::InvalidDimensions { width, height })?;
        if width == 0 || height == 0 || pixels > Self::MAX_PIXELS {
            return Err(BufferError::InvalidDimensions { width, height });
        }
        let mut data = Vec::with_capacity(total);
        for _ in 0..pixels {
            data.push(fill.r);
            data.push(fill.g);
            data.push(fill.b);
            data.push(fill.a);
        }
        Ok(Self {
            width,
            height,
            data,
        })
    }

    pub fn from_raw(width: u32, height: u32, data: Vec<u16>) -> Result<Self, BufferError> {
        let pixels = (width as usize)
            .checked_mul(height as usize)
            .ok_or(BufferError::InvalidDimensions { width, height })?;
        let expected = pixels
            .checked_mul(4)
            .ok_or(BufferError::InvalidDimensions { width, height })?;
        if width == 0 || height == 0 || pixels > Self::MAX_PIXELS {
            return Err(BufferError::InvalidDimensions { width, height });
        }
        if data.len() != expected {
            return Err(BufferError::LengthMismatch {
                width,
                height,
                expected,
                actual: data.len(),
            });
        }
        Ok(Self {
            width,
            height,
            data,
        })
    }

    #[inline]
    pub fn pixel_count(&self) -> usize {
        (self.width as usize).saturating_mul(self.height as usize)
    }

    #[inline]
    pub fn byte_len(&self) -> usize {
        self.data.len().saturating_mul(std::mem::size_of::<u16>())
    }

    #[inline]
    pub fn get_pixel(&self, x: u32, y: u32) -> Option<Rgba16> {
        if x >= self.width || y >= self.height {
            return None;
        }
        let idx = ((y as usize) * (self.width as usize) + (x as usize)) * 4;
        let slice = self.data.get(idx..idx + 4)?;
        Some(Rgba16 {
            r: slice[0],
            g: slice[1],
            b: slice[2],
            a: slice[3],
        })
    }

    #[inline]
    pub fn set_pixel(&mut self, x: u32, y: u32, px: Rgba16) {
        if x >= self.width || y >= self.height {
            return;
        }
        let idx = ((y as usize) * (self.width as usize) + (x as usize)) * 4;
        if let Some(slice) = self.data.get_mut(idx..idx + 4) {
            slice[0] = px.r;
            slice[1] = px.g;
            slice[2] = px.b;
            slice[3] = px.a;
        }
    }

    /// Converts to interleaved 8-bit `RGBA` bytes (`width * height * 4`).
    pub fn to_rgba8_vec(&self) -> Vec<u8> {
        self.data
            .iter()
            .map(|&v| ((u32::from(v) + 128) / 257) as u8)
            .collect()
    }

    /// Converts to interleaved 8-bit `RGB` bytes (`width * height * 3`), dropping alpha.
    pub fn to_rgb8_vec(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(self.pixel_count() * 3);
        for px in self.data.as_chunks::<4>().0 {
            out.push(((u32::from(px[0]) + 128) / 257) as u8);
            out.push(((u32::from(px[1]) + 128) / 257) as u8);
            out.push(((u32::from(px[2]) + 128) / 257) as u8);
        }
        out
    }

    /// Losslessly applies EXIF orientation tags `1..=8` in 16-bit space using
    /// cache-tiled parallel strips.
    #[must_use]
    pub fn apply_exif_orientation(&self, orientation: u8) -> Self {
        let w = self.width as usize;
        let h = self.height as usize;
        if orientation <= 1 || orientation > 8 || w == 0 || h == 0 {
            return self.clone();
        }
        let (out_w, out_h) = match orientation {
            5..=8 => (h, w),
            _ => (w, h),
        };
        let mut out = vec![0u16; out_w * out_h * 4];
        const TILE: usize = 32;
        let src_data = &self.data;
        out.par_chunks_mut(TILE * out_w * 4)
            .enumerate()
            .for_each(|(strip_idx, dst_strip)| {
                let dy_base = strip_idx * TILE;
                let strip_h = dst_strip.len() / (out_w * 4);
                for dx_base in (0..out_w).step_by(TILE) {
                    let dx_end = (dx_base + TILE).min(out_w);
                    for local_y in 0..strip_h {
                        let dy = dy_base + local_y;
                        let dst_row = local_y * out_w * 4;
                        for dx in dx_base..dx_end {
                            let (sx, sy) = inverse_orient_coords(dx, dy, w, h, orientation);
                            let src_idx = (sy * w + sx) * 4;
                            let dst_idx = dst_row + dx * 4;
                            if let (Some(src), Some(dst)) = (
                                src_data.get(src_idx..src_idx + 4),
                                dst_strip.get_mut(dst_idx..dst_idx + 4),
                            ) {
                                dst.copy_from_slice(src);
                            }
                        }
                    }
                }
            });
        Self {
            width: out_w as u32,
            height: out_h as u32,
            data: out,
        }
    }

    /// Fused parallel conversion from tightly-packed 8-bit `RGB` into an EXIF-oriented
    /// 16-bit `RGBA` buffer, avoiding an intermediate full-size 16-bit allocation.
    pub fn from_rgb8_oriented(
        width: u32,
        height: u32,
        rgb8: &[u8],
        orientation: u8,
    ) -> Result<Self, BufferError> {
        let pixels = (width as usize)
            .checked_mul(height as usize)
            .ok_or(BufferError::InvalidDimensions { width, height })?;
        let expected = pixels
            .checked_mul(3)
            .ok_or(BufferError::InvalidDimensions { width, height })?;
        if width == 0 || height == 0 || pixels > Self::MAX_PIXELS {
            return Err(BufferError::InvalidDimensions { width, height });
        }
        if rgb8.len() != expected {
            return Err(BufferError::LengthMismatch {
                width,
                height,
                expected,
                actual: rgb8.len(),
            });
        }
        let w = width as usize;
        let h = height as usize;
        let oriented = (2..=8).contains(&orientation);
        let (out_w, out_h) = if matches!(orientation, 5..=8) {
            (h, w)
        } else {
            (w, h)
        };
        let mut out = vec![0u16; pixels * 4];
        if !oriented {
            const CHUNK_PX: usize = 16_384;
            out.par_chunks_mut(CHUNK_PX * 4)
                .enumerate()
                .for_each(|(chunk_idx, dst_chunk)| {
                    let src_start = chunk_idx * CHUNK_PX * 3;
                    let px_count = dst_chunk.len() / 4;
                    let src_slice = &rgb8[src_start..src_start + px_count * 3];
                    for (dst, src) in dst_chunk
                        .as_chunks_mut::<4>()
                        .0
                        .iter_mut()
                        .zip(src_slice.as_chunks::<3>().0)
                    {
                        dst[0] = u16::from(src[0]) * 257;
                        dst[1] = u16::from(src[1]) * 257;
                        dst[2] = u16::from(src[2]) * 257;
                        dst[3] = u16::MAX;
                    }
                });
        } else {
            const TILE: usize = 32;
            out.par_chunks_mut(TILE * out_w * 4)
                .enumerate()
                .for_each(|(strip_idx, dst_strip)| {
                    let dy_base = strip_idx * TILE;
                    let strip_h = dst_strip.len() / (out_w * 4);
                    for dx_base in (0..out_w).step_by(TILE) {
                        let dx_end = (dx_base + TILE).min(out_w);
                        for local_y in 0..strip_h {
                            let dy = dy_base + local_y;
                            let dst_row = local_y * out_w * 4;
                            for dx in dx_base..dx_end {
                                let (sx, sy) = inverse_orient_coords(dx, dy, w, h, orientation);
                                let src_idx = (sy * w + sx) * 3;
                                let dst_idx = dst_row + dx * 4;
                                if let (Some(src), Some(dst)) = (
                                    rgb8.get(src_idx..src_idx + 3),
                                    dst_strip.get_mut(dst_idx..dst_idx + 4),
                                ) {
                                    dst[0] = u16::from(src[0]) * 257;
                                    dst[1] = u16::from(src[1]) * 257;
                                    dst[2] = u16::from(src[2]) * 257;
                                    dst[3] = u16::MAX;
                                }
                            }
                        }
                    }
                });
        }
        Ok(Self {
            width: out_w as u32,
            height: out_h as u32,
            data: out,
        })
    }

    /// Fused parallel conversion from tightly-packed 8-bit `RGBA` into an EXIF-oriented
    /// 16-bit `RGBA` buffer.
    pub fn from_rgba8_oriented(
        width: u32,
        height: u32,
        rgba8: &[u8],
        orientation: u8,
    ) -> Result<Self, BufferError> {
        let pixels = (width as usize)
            .checked_mul(height as usize)
            .ok_or(BufferError::InvalidDimensions { width, height })?;
        let expected = pixels
            .checked_mul(4)
            .ok_or(BufferError::InvalidDimensions { width, height })?;
        if width == 0 || height == 0 || pixels > Self::MAX_PIXELS {
            return Err(BufferError::InvalidDimensions { width, height });
        }
        if rgba8.len() != expected {
            return Err(BufferError::LengthMismatch {
                width,
                height,
                expected,
                actual: rgba8.len(),
            });
        }
        let w = width as usize;
        let h = height as usize;
        let oriented = (2..=8).contains(&orientation);
        let (out_w, out_h) = if matches!(orientation, 5..=8) {
            (h, w)
        } else {
            (w, h)
        };
        let mut out = vec![0u16; expected];
        if !oriented {
            const CHUNK_PX: usize = 16_384;
            out.par_chunks_mut(CHUNK_PX * 4)
                .enumerate()
                .for_each(|(chunk_idx, dst_chunk)| {
                    let src_start = chunk_idx * CHUNK_PX * 4;
                    let src_slice = &rgba8[src_start..src_start + dst_chunk.len()];
                    for (dst, src) in dst_chunk
                        .as_chunks_mut::<4>()
                        .0
                        .iter_mut()
                        .zip(src_slice.as_chunks::<4>().0)
                    {
                        dst[0] = u16::from(src[0]) * 257;
                        dst[1] = u16::from(src[1]) * 257;
                        dst[2] = u16::from(src[2]) * 257;
                        dst[3] = u16::from(src[3]) * 257;
                    }
                });
        } else {
            const TILE: usize = 32;
            out.par_chunks_mut(TILE * out_w * 4)
                .enumerate()
                .for_each(|(strip_idx, dst_strip)| {
                    let dy_base = strip_idx * TILE;
                    let strip_h = dst_strip.len() / (out_w * 4);
                    for dx_base in (0..out_w).step_by(TILE) {
                        let dx_end = (dx_base + TILE).min(out_w);
                        for local_y in 0..strip_h {
                            let dy = dy_base + local_y;
                            let dst_row = local_y * out_w * 4;
                            for dx in dx_base..dx_end {
                                let (sx, sy) = inverse_orient_coords(dx, dy, w, h, orientation);
                                let src_idx = (sy * w + sx) * 4;
                                let dst_idx = dst_row + dx * 4;
                                if let (Some(src), Some(dst)) = (
                                    rgba8.get(src_idx..src_idx + 4),
                                    dst_strip.get_mut(dst_idx..dst_idx + 4),
                                ) {
                                    dst[0] = u16::from(src[0]) * 257;
                                    dst[1] = u16::from(src[1]) * 257;
                                    dst[2] = u16::from(src[2]) * 257;
                                    dst[3] = u16::from(src[3]) * 257;
                                }
                            }
                        }
                    }
                });
        }
        Ok(Self {
            width: out_w as u32,
            height: out_h as u32,
            data: out,
        })
    }

    /// Direct box-filter downsample from 8-bit `RGB` into a small 16-bit `RGBA` thumbnail
    /// buffer, skipping full-resolution 16-bit allocation and CMS work.
    pub fn downsample_from_rgb8(
        width: u32,
        height: u32,
        rgb8: &[u8],
        max_edge: u32,
    ) -> Result<Self, BufferError> {
        let pixels = (width as usize)
            .checked_mul(height as usize)
            .ok_or(BufferError::InvalidDimensions { width, height })?;
        let expected = pixels
            .checked_mul(3)
            .ok_or(BufferError::InvalidDimensions { width, height })?;
        if width == 0 || height == 0 || pixels > Self::MAX_PIXELS {
            return Err(BufferError::InvalidDimensions { width, height });
        }
        if rgb8.len() != expected {
            return Err(BufferError::LengthMismatch {
                width,
                height,
                expected,
                actual: rgb8.len(),
            });
        }
        let max_edge = max_edge.max(1);
        if width <= max_edge && height <= max_edge {
            return Self::from_rgb8_oriented(width, height, rgb8, 1);
        }
        let scale = (max_edge as f64 / width as f64).min(max_edge as f64 / height as f64);
        let dst_w = ((width as f64 * scale).round() as u32).clamp(1, max_edge);
        let dst_h = ((height as f64 * scale).round() as u32).clamp(1, max_edge);
        let mut out = Vec::with_capacity((dst_w as usize) * (dst_h as usize) * 4);
        let sw = width as usize;
        for dy in 0..dst_h {
            let sy0 = ((u64::from(dy) * u64::from(height)) / u64::from(dst_h)) as usize;
            let sy1 = (((u64::from(dy + 1) * u64::from(height)) / u64::from(dst_h)) as usize)
                .max(sy0 + 1)
                .min(height as usize);
            let step_y = ((sy1 - sy0) / 8).max(1);
            for dx in 0..dst_w {
                let sx0 = ((u64::from(dx) * u64::from(width)) / u64::from(dst_w)) as usize;
                let sx1 = (((u64::from(dx + 1) * u64::from(width)) / u64::from(dst_w)) as usize)
                    .max(sx0 + 1)
                    .min(width as usize);
                let step_x = ((sx1 - sx0) / 8).max(1);

                let (mut r_acc, mut g_acc, mut b_acc, mut count) = (0u64, 0u64, 0u64, 0u64);
                let mut sy = sy0;
                while sy < sy1 {
                    let row = sy * sw;
                    let mut sx = sx0;
                    while sx < sx1 {
                        let idx = (row + sx) * 3;
                        if let Some(px) = rgb8.get(idx..idx + 3) {
                            r_acc += u64::from(px[0]);
                            g_acc += u64::from(px[1]);
                            b_acc += u64::from(px[2]);
                            count += 1;
                        }
                        sx += step_x;
                    }
                    sy += step_y;
                }
                let div = count.max(1);
                let half = div / 2;
                out.push(((r_acc * 257 + half) / div) as u16);
                out.push(((g_acc * 257 + half) / div) as u16);
                out.push(((b_acc * 257 + half) / div) as u16);
                out.push(u16::MAX);
            }
        }
        Ok(Self {
            width: dst_w,
            height: dst_h,
            data: out,
        })
    }

    /// Direct box-filter downsample from 8-bit `RGBA` into a small 16-bit `RGBA` thumbnail
    /// buffer, skipping full-resolution 16-bit allocation and CMS work.
    pub fn downsample_from_rgba8(
        width: u32,
        height: u32,
        rgba8: &[u8],
        max_edge: u32,
    ) -> Result<Self, BufferError> {
        let pixels = (width as usize)
            .checked_mul(height as usize)
            .ok_or(BufferError::InvalidDimensions { width, height })?;
        let expected = pixels
            .checked_mul(4)
            .ok_or(BufferError::InvalidDimensions { width, height })?;
        if width == 0 || height == 0 || pixels > Self::MAX_PIXELS {
            return Err(BufferError::InvalidDimensions { width, height });
        }
        if rgba8.len() != expected {
            return Err(BufferError::LengthMismatch {
                width,
                height,
                expected,
                actual: rgba8.len(),
            });
        }
        let max_edge = max_edge.max(1);
        if width <= max_edge && height <= max_edge {
            return Self::from_rgba8_oriented(width, height, rgba8, 1);
        }
        let scale = (max_edge as f64 / width as f64).min(max_edge as f64 / height as f64);
        let dst_w = ((width as f64 * scale).round() as u32).clamp(1, max_edge);
        let dst_h = ((height as f64 * scale).round() as u32).clamp(1, max_edge);
        let mut out = Vec::with_capacity((dst_w as usize) * (dst_h as usize) * 4);
        let sw = width as usize;
        for dy in 0..dst_h {
            let sy0 = ((u64::from(dy) * u64::from(height)) / u64::from(dst_h)) as usize;
            let sy1 = (((u64::from(dy + 1) * u64::from(height)) / u64::from(dst_h)) as usize)
                .max(sy0 + 1)
                .min(height as usize);
            let step_y = ((sy1 - sy0) / 8).max(1);
            for dx in 0..dst_w {
                let sx0 = ((u64::from(dx) * u64::from(width)) / u64::from(dst_w)) as usize;
                let sx1 = (((u64::from(dx + 1) * u64::from(width)) / u64::from(dst_w)) as usize)
                    .max(sx0 + 1)
                    .min(width as usize);
                let step_x = ((sx1 - sx0) / 8).max(1);

                let (mut r_acc, mut g_acc, mut b_acc, mut a_acc, mut count) =
                    (0u64, 0u64, 0u64, 0u64, 0u64);
                let mut sy = sy0;
                while sy < sy1 {
                    let row = sy * sw;
                    let mut sx = sx0;
                    while sx < sx1 {
                        let idx = (row + sx) * 4;
                        if let Some(px) = rgba8.get(idx..idx + 4) {
                            r_acc += u64::from(px[0]);
                            g_acc += u64::from(px[1]);
                            b_acc += u64::from(px[2]);
                            a_acc += u64::from(px[3]);
                            count += 1;
                        }
                        sx += step_x;
                    }
                    sy += step_y;
                }
                let div = count.max(1);
                let half = div / 2;
                out.push(((r_acc * 257 + half) / div) as u16);
                out.push(((g_acc * 257 + half) / div) as u16);
                out.push(((b_acc * 257 + half) / div) as u16);
                out.push(((a_acc * 257 + half) / div) as u16);
            }
        }
        Ok(Self {
            width: dst_w,
            height: dst_h,
            data: out,
        })
    }

    /// Applies ISOBMFF/AVIF `irot` (angle CCW: 0, 90, 180, 270) followed by optional `imir`
    /// (`axis == 0`: horizontal flip / left-right across vertical axis;
    ///  `axis == 1`: vertical flip / top-bottom across horizontal axis).
    #[must_use]
    pub fn apply_avif_irot_imir(&self, angle_ccw: u16, mirror_axis: Option<u8>) -> Self {
        let rotated = match angle_ccw % 360 {
            90 => self.apply_exif_orientation(8),  // 90 CCW == 270 CW
            180 => self.apply_exif_orientation(3), // 180
            270 => self.apply_exif_orientation(6), // 270 CCW == 90 CW
            _ => self.clone(),
        };
        match mirror_axis {
            Some(0) => rotated.apply_exif_orientation(2), // left-right flip
            Some(1) => rotated.apply_exif_orientation(4), // top-bottom flip
            _ => rotated,
        }
    }

    /// High-quality 16-bit box-filter downsample preserving aspect ratio so `max(w, h) <= max_edge`.
    /// Images already smaller than `max_edge` are returned unchanged.
    #[must_use]
    pub fn downsample_box_16(&self, max_edge: u32) -> Self {
        let src_w = self.width.max(1);
        let src_h = self.height.max(1);
        let max_edge = max_edge.max(1);
        if src_w <= max_edge && src_h <= max_edge {
            return self.clone();
        }
        let scale = (max_edge as f64 / src_w as f64).min(max_edge as f64 / src_h as f64);
        let dst_w = ((src_w as f64 * scale).round() as u32).clamp(1, max_edge);
        let dst_h = ((src_h as f64 * scale).round() as u32).clamp(1, max_edge);

        let mut out = Vec::with_capacity((dst_w as usize) * (dst_h as usize) * 4);
        let sw = src_w as usize;
        for dy in 0..dst_h {
            let sy0 = ((u64::from(dy) * u64::from(src_h)) / u64::from(dst_h)) as usize;
            let sy1 = (((u64::from(dy + 1) * u64::from(src_h)) / u64::from(dst_h)) as usize)
                .max(sy0 + 1)
                .min(src_h as usize);
            // Bound taps per axis for multi-megapixel inputs while still covering the full box.
            let step_y = ((sy1 - sy0) / 8).max(1);
            for dx in 0..dst_w {
                let sx0 = ((u64::from(dx) * u64::from(src_w)) / u64::from(dst_w)) as usize;
                let sx1 = (((u64::from(dx + 1) * u64::from(src_w)) / u64::from(dst_w)) as usize)
                    .max(sx0 + 1)
                    .min(src_w as usize);
                let step_x = ((sx1 - sx0) / 8).max(1);

                let mut r_acc = 0u64;
                let mut g_acc = 0u64;
                let mut b_acc = 0u64;
                let mut a_acc = 0u64;
                let mut count = 0u64;
                let mut sy = sy0;
                while sy < sy1 {
                    let row = sy * sw;
                    let mut sx = sx0;
                    while sx < sx1 {
                        let idx = (row + sx) * 4;
                        if let Some(px) = self.data.get(idx..idx + 4) {
                            r_acc += u64::from(px[0]);
                            g_acc += u64::from(px[1]);
                            b_acc += u64::from(px[2]);
                            a_acc += u64::from(px[3]);
                            count += 1;
                        }
                        sx += step_x;
                    }
                    sy += step_y;
                }
                let div = count.max(1);
                let half = div / 2;
                out.push(((r_acc + half) / div) as u16);
                out.push(((g_acc + half) / div) as u16);
                out.push(((b_acc + half) / div) as u16);
                out.push(((a_acc + half) / div) as u16);
            }
        }
        Self {
            width: dst_w,
            height: dst_h,
            data: out,
        }
    }
}

/// Maps destination pixel `(dx, dy)` back to source pixel `(sx, sy)` for EXIF orientations `1..=8`.
#[inline]
fn inverse_orient_coords(
    dx: usize,
    dy: usize,
    w: usize,
    h: usize,
    orientation: u8,
) -> (usize, usize) {
    match orientation {
        2 => (w - 1 - dx, dy),         // Flip horizontal
        3 => (w - 1 - dx, h - 1 - dy), // Rotate 180
        4 => (dx, h - 1 - dy),         // Flip vertical
        5 => (dy, dx),                 // Transpose
        6 => (dy, h - 1 - dx),         // Rotate 90 CW
        7 => (w - 1 - dy, h - 1 - dx), // Transverse
        8 => (w - 1 - dy, dx),         // Rotate 270 CW
        _ => (dx, dy),
    }
}
