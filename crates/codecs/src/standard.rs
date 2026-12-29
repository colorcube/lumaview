//! Standard format decoder using `image` 0.25 (JPEG, PNG, TIFF, WebP, BMP, GIF, QOI).
//! Preserves 16-bit depth, alpha channels, ICC profiles (including Grayscale & CMYK ICC),
//! PNG `cICP` chunks, and lossless EXIF orientation transforms.

use crate::cicp::resolve_cicp_and_tonemap;
use crate::formats::ImageFormatKind;
use crate::{CodecError, DecodedImage, DecodedPixels, extract_exif_from_container};
use image::{ColorType, DynamicImage, ImageDecoder, ImageFormat, ImageReader};
use lumaview_cms::{
    DisplayColorSpace, IccProfile, ProfileColorModel, RgbaBuffer16, SourceProfile,
    transform_rgba16_in_place,
};
use std::io::Cursor;

pub fn decode_standard(
    bytes: &[u8],
    format: ImageFormatKind,
    source_label: &str,
) -> Result<DecodedImage, CodecError> {
    let img_fmt = match format {
        ImageFormatKind::Jpeg => ImageFormat::Jpeg,
        ImageFormatKind::Png => ImageFormat::Png,
        ImageFormatKind::Tiff => ImageFormat::Tiff,
        ImageFormatKind::Webp => ImageFormat::WebP,
        ImageFormatKind::Bmp => ImageFormat::Bmp,
        ImageFormatKind::Gif => ImageFormat::Gif,
        ImageFormatKind::Qoi => ImageFormat::Qoi,
        ImageFormatKind::Avif | ImageFormatKind::Jxl => {
            return Err(CodecError::UnsupportedFormat(format.name().to_string()));
        }
    };

    let mut reader = ImageReader::with_format(Cursor::new(bytes), img_fmt);
    reader.no_limits();

    let mut decoder = reader.into_decoder().map_err(|e| CodecError::Decode {
        path: source_label.to_string(),
        reason: e.to_string(),
    })?;
    let (width, height) = decoder.dimensions();
    let total_px = (width as usize)
        .checked_mul(height as usize)
        .ok_or(CodecError::UnsupportedDimensions { width, height })?;
    if width == 0
        || height == 0
        || width > 32767
        || height > 32767
        || total_px > RgbaBuffer16::MAX_PIXELS
    {
        return Err(CodecError::UnsupportedDimensions { width, height });
    }

    let decoder_icc = decoder.icc_profile().ok().flatten();
    let color_type = decoder.color_type();
    let orientation = decoder
        .orientation()
        .ok()
        .map(orientation_to_exif)
        .unwrap_or(1);

    let exif_meta = extract_exif_from_container(bytes);
    let final_orientation = if orientation > 1 {
        orientation
    } else {
        exif_meta.orientation
    };

    let dyn_img = DynamicImage::from_decoder(decoder).map_err(|e| CodecError::Decode {
        path: source_label.to_string(),
        reason: e.to_string(),
    })?;

    let bit_depth = match dyn_img.color() {
        ColorType::L16 | ColorType::La16 | ColorType::Rgb16 | ColorType::Rgba16 => 16,
        _ => 8,
    };
    let has_alpha = matches!(
        color_type,
        ColorType::La8 | ColorType::La16 | ColorType::Rgba8 | ColorType::Rgba16
    );

    let parsed_icc = decoder_icc
        .as_deref()
        .and_then(|s| IccProfile::from_bytes(s).ok())
        .or_else(|| fallback_find_icc(bytes, format));

    // Preserve native Grayscale+Alpha buffers when a Grayscale ICC profile is embedded.
    if matches!(
        color_type,
        ColorType::L8 | ColorType::L16 | ColorType::La8 | ColorType::La16
    ) && parsed_icc
        .as_ref()
        .is_some_and(|p| p.color_model() == ProfileColorModel::Gray)
    {
        let la16 = dyn_img.to_luma_alpha16();
        let (ga_w, ga_h, ga_data) = apply_orientation_gray_alpha16(
            la16.width(),
            la16.height(),
            la16.into_raw(),
            final_orientation,
        );
        let source_profile = parsed_icc
            .map(SourceProfile::Icc)
            .unwrap_or(SourceProfile::ImplicitSrgb);
        return Ok(DecodedImage {
            pixels: DecodedPixels::GrayAlpha16 {
                width: ga_w,
                height: ga_h,
                data: ga_data,
            },
            has_alpha,
            bit_depth_per_channel: bit_depth,
            format,
            profile_name: source_profile.display_name(),
            source_profile,
            exif_orientation: final_orientation,
            camera_model: exif_meta.camera_model,
            exposure_info: exif_meta.exposure_info,
        });
    }

    let mut rgba_buf = match dyn_img {
        DynamicImage::ImageRgb8(rgb) => {
            let (w, h) = (rgb.width(), rgb.height());
            RgbaBuffer16::from_rgb8_oriented(w, h, rgb.as_raw(), final_orientation)
        }
        DynamicImage::ImageRgba8(rgba) => {
            let (w, h) = (rgba.width(), rgba.height());
            RgbaBuffer16::from_rgba8_oriented(w, h, rgba.as_raw(), final_orientation)
        }
        other => {
            let rgba16_img = other.to_rgba16();
            let (w, h) = (rgba16_img.width(), rgba16_img.height());
            RgbaBuffer16::from_raw(w, h, rgba16_img.into_raw()).map(|b| {
                if final_orientation > 1 {
                    b.apply_exif_orientation(final_orientation)
                } else {
                    b
                }
            })
        }
    }
    .map_err(|e| CodecError::Decode {
        path: source_label.to_string(),
        reason: e.to_string(),
    })?;

    let source_profile = if let Some(prof) = parsed_icc {
        SourceProfile::Icc(prof)
    } else if format == ImageFormatKind::Png
        && let Some((p, t)) = find_png_cicp(bytes)
    {
        resolve_cicp_and_tonemap(p, t, &mut rgba_buf)
    } else {
        SourceProfile::ImplicitSrgb
    };

    Ok(DecodedImage {
        pixels: DecodedPixels::Rgba16(rgba_buf),
        has_alpha,
        bit_depth_per_channel: bit_depth,
        format,
        profile_name: source_profile.display_name(),
        source_profile,
        exif_orientation: final_orientation,
        camera_model: exif_meta.camera_model,
        exposure_info: exif_meta.exposure_info,
    })
}

/// Fast color-managed thumbnail decoder: downsamples 8-bit RGB/RGBA directly from the
/// decoded buffer, then applies EXIF orientation and `liblcms2` only on the small thumbnail.
pub fn decode_standard_thumbnail(
    bytes: &[u8],
    format: ImageFormatKind,
    source_label: &str,
    max_edge: u32,
    target: DisplayColorSpace,
) -> Result<RgbaBuffer16, CodecError> {
    let img_fmt = match format {
        ImageFormatKind::Jpeg => ImageFormat::Jpeg,
        ImageFormatKind::Png => ImageFormat::Png,
        ImageFormatKind::Tiff => ImageFormat::Tiff,
        ImageFormatKind::Webp => ImageFormat::WebP,
        ImageFormatKind::Bmp => ImageFormat::Bmp,
        ImageFormatKind::Gif => ImageFormat::Gif,
        ImageFormatKind::Qoi => ImageFormat::Qoi,
        ImageFormatKind::Avif | ImageFormatKind::Jxl => {
            return Err(CodecError::UnsupportedFormat(format.name().to_string()));
        }
    };

    let mut reader = ImageReader::with_format(Cursor::new(bytes), img_fmt);
    reader.no_limits();

    let mut decoder = reader.into_decoder().map_err(|e| CodecError::Decode {
        path: source_label.to_string(),
        reason: e.to_string(),
    })?;
    let (width, height) = decoder.dimensions();
    let total_px = (width as usize)
        .checked_mul(height as usize)
        .ok_or(CodecError::UnsupportedDimensions { width, height })?;
    if width == 0
        || height == 0
        || width > 32767
        || height > 32767
        || total_px > RgbaBuffer16::MAX_PIXELS
    {
        return Err(CodecError::UnsupportedDimensions { width, height });
    }

    let decoder_icc = decoder.icc_profile().ok().flatten();
    let color_type = decoder.color_type();
    let orientation = decoder
        .orientation()
        .ok()
        .map(orientation_to_exif)
        .unwrap_or(1);

    let parsed_icc = decoder_icc
        .as_deref()
        .and_then(|s| IccProfile::from_bytes(s).ok())
        .or_else(|| fallback_find_icc(bytes, format));

    // Delegate Grayscale+ICC images to the full path so Grayscale ICC transforms stay accurate.
    if matches!(
        color_type,
        ColorType::L8 | ColorType::L16 | ColorType::La8 | ColorType::La16
    ) && parsed_icc
        .as_ref()
        .is_some_and(|p| p.color_model() == ProfileColorModel::Gray)
    {
        let decoded = decode_standard(bytes, format, source_label)?;
        return Ok(decoded
            .into_display_rgba16(target)
            .downsample_box_16(max_edge));
    }

    let exif_meta = extract_exif_from_container(bytes);
    let final_orientation = if orientation > 1 {
        orientation
    } else {
        exif_meta.orientation
    };

    let dyn_img = DynamicImage::from_decoder(decoder).map_err(|e| CodecError::Decode {
        path: source_label.to_string(),
        reason: e.to_string(),
    })?;

    let mut small = match dyn_img {
        DynamicImage::ImageRgb8(rgb) => {
            RgbaBuffer16::downsample_from_rgb8(rgb.width(), rgb.height(), rgb.as_raw(), max_edge)
        }
        DynamicImage::ImageRgba8(rgba) => RgbaBuffer16::downsample_from_rgba8(
            rgba.width(),
            rgba.height(),
            rgba.as_raw(),
            max_edge,
        ),
        other => {
            let rgba16 = other.to_rgba16();
            RgbaBuffer16::from_raw(rgba16.width(), rgba16.height(), rgba16.into_raw())
                .map(|b| b.downsample_box_16(max_edge))
        }
    }
    .map_err(|e| CodecError::Decode {
        path: source_label.to_string(),
        reason: e.to_string(),
    })?;

    if final_orientation > 1 {
        small = small.apply_exif_orientation(final_orientation);
    }

    let source_profile = if let Some(prof) = parsed_icc {
        SourceProfile::Icc(prof)
    } else if format == ImageFormatKind::Png
        && let Some((p, t)) = find_png_cicp(bytes)
    {
        resolve_cicp_and_tonemap(p, t, &mut small)
    } else {
        SourceProfile::ImplicitSrgb
    };

    transform_rgba16_in_place(&mut small, &source_profile, target);
    Ok(small)
}

fn orientation_to_exif(o: image::metadata::Orientation) -> u8 {
    use image::metadata::Orientation;
    match o {
        Orientation::NoTransforms => 1,
        Orientation::FlipHorizontal => 2,
        Orientation::Rotate180 => 3,
        Orientation::FlipVertical => 4,
        Orientation::Rotate90FlipH => 5,
        Orientation::Rotate90 => 6,
        Orientation::Rotate270FlipH => 7,
        Orientation::Rotate270 => 8,
    }
}

fn apply_orientation_gray_alpha16(
    width: u32,
    height: u32,
    data: Vec<u16>,
    orientation: u8,
) -> (u32, u32, Vec<u16>) {
    if orientation <= 1 || orientation > 8 {
        return (width, height, data);
    }
    let w = width as usize;
    let h = height as usize;
    let (out_w, out_h) = match orientation {
        5..=8 => (h, w),
        _ => (w, h),
    };
    let mut out = vec![0u16; out_w * out_h * 2];
    for sy in 0..h {
        for sx in 0..w {
            let (dx, dy) = match orientation {
                2 => (w - 1 - sx, sy),
                3 => (w - 1 - sx, h - 1 - sy),
                4 => (sx, h - 1 - sy),
                5 => (sy, sx),
                6 => (h - 1 - sy, sx),
                7 => (h - 1 - sy, w - 1 - sx),
                8 => (sy, w - 1 - sx),
                _ => (sx, sy),
            };
            let src_i = (sy * w + sx) * 2;
            let dst_i = (dy * out_w + dx) * 2;
            if let (Some(src), Some(dst)) =
                (data.get(src_i..src_i + 2), out.get_mut(dst_i..dst_i + 2))
            {
                dst.copy_from_slice(src);
            }
        }
    }
    (out_w as u32, out_h as u32, out)
}

/// Scans PNG chunks for a `cICP` chunk (4 bytes: primaries, transfer, matrix, full_range).
fn find_png_cicp(bytes: &[u8]) -> Option<(u8, u8)> {
    if !bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        return None;
    }
    let mut pos = 8usize;
    while let Some(len_bytes) = bytes.get(pos..pos + 4) {
        let len = usize::try_from(u32::from_be_bytes(len_bytes.try_into().ok()?)).ok()?;
        let kind = bytes.get(pos + 4..pos + 8)?;
        if kind == b"cICP" && len >= 2 {
            let d = bytes.get(pos + 8..pos + 8 + len)?;
            return Some((d[0], d[1]));
        }
        if kind == b"IDAT" || kind == b"IEND" {
            return None;
        }
        pos = pos.checked_add(12)?.checked_add(len)?;
    }
    None
}

/// Fallback extractor for WebP RIFF `ICCP` chunk or raw embedded `acsp` ICC profile.
fn fallback_find_icc(bytes: &[u8], format: ImageFormatKind) -> Option<IccProfile> {
    if format == ImageFormatKind::Webp && bytes.len() >= 12 && bytes.get(0..4) == Some(b"RIFF") {
        let mut pos = 12usize;
        while let Some(fourcc) = bytes.get(pos..pos + 4) {
            let size = u32::from_le_bytes(bytes.get(pos + 4..pos + 8)?.try_into().ok()?) as usize;
            if fourcc == b"ICCP"
                && let Some(payload) =
                    bytes.get(pos + 8..pos.saturating_add(8).saturating_add(size))
                && let Ok(prof) = IccProfile::from_bytes(payload)
            {
                return Some(prof);
            }
            let padded = size.saturating_add(size & 1);
            pos = pos.checked_add(8)?.checked_add(padded)?;
        }
    }
    // Generic uncompressed ICC signature fallback (bounded to JPEG header/APP segments).
    if matches!(format, ImageFormatKind::Tiff | ImageFormatKind::Jpeg) {
        let search_slice = if format == ImageFormatKind::Jpeg {
            let cap = bytes.len().min(256 * 1024);
            let head = &bytes[..cap];
            let end = head
                .windows(2)
                .position(|w| w == [0xFF, 0xDA])
                .unwrap_or(cap);
            &head[..end]
        } else {
            bytes
        };
        if let Some(pos) = search_slice.windows(4).position(|w| w == b"acsp")
            && pos >= 36
            && let Some(slice) = search_slice.get(pos - 36..)
            && let Ok(prof) = IccProfile::from_bytes(slice)
        {
            return Some(prof);
        }
    }
    None
}
