//! Pure-Rust AVIF decoder powered by `zenavif` (`rav1d-safe` + `zenavif-parse`).
//! Supports 8-, 10-, and 12-bit AVIF streams, alpha channels, embedded ICC profiles,
//! CICP/NCLX signaling, HDR PQ/HLG tone mapping, and ISOBMFF `irot`/`imir` orientation.

use crate::cicp::resolve_cicp_and_tonemap;
use crate::formats::ImageFormatKind;
use crate::{CodecError, DecodedImage, DecodedPixels, extract_exif_from_raw};
use lumaview_cms::{IccProfile, RgbaBuffer16, SourceProfile};
use zenavif::{DecoderConfig, ManagedAvifDecoder, Unstoppable};

pub fn decode_avif(bytes: &[u8], source_label: &str) -> Result<DecodedImage, CodecError> {
    let config = DecoderConfig::new();
    let mut decoder = ManagedAvifDecoder::new(bytes, &config).map_err(|e| CodecError::Decode {
        path: source_label.to_string(),
        reason: e.to_string(),
    })?;

    let (pixel_buf, info) = decoder
        .decode_full(&Unstoppable)
        .map_err(|e| CodecError::Decode {
            path: source_label.to_string(),
            reason: e.to_string(),
        })?;

    let width = pixel_buf.width();
    let height = pixel_buf.height();
    let pixels = (width as usize)
        .checked_mul(height as usize)
        .ok_or(CodecError::UnsupportedDimensions { width, height })?;
    if width == 0
        || height == 0
        || width > 32767
        || height > 32767
        || pixels > RgbaBuffer16::MAX_PIXELS
    {
        return Err(CodecError::UnsupportedDimensions { width, height });
    }

    let desc = pixel_buf.descriptor();
    let raw = pixel_buf.copy_to_contiguous_bytes();
    let rgba = convert_pixel_bytes_to_rgba16(
        &raw,
        pixels,
        desc.channel_type().byte_size(),
        desc.channel_type().is_float(),
        desc.layout().channels(),
        desc.layout().has_alpha(),
    )
    .ok_or_else(|| CodecError::Decode {
        path: source_label.to_string(),
        reason: format!("unsupported AVIF pixel layout: {}", desc.layout()),
    })?;

    let mut rgba_buf =
        RgbaBuffer16::from_raw(width, height, rgba).map_err(|e| CodecError::Decode {
            path: source_label.to_string(),
            reason: e.to_string(),
        })?;

    // Apply ISOBMFF container transforms (`irot` followed by `imir`) in 16-bit space.
    let angle = info.rotation.map_or(0, |r| r.angle);
    let mirror = info.mirror.map(|m| m.axis);
    if angle % 360 != 0 || mirror.is_some() {
        rgba_buf = rgba_buf.apply_avif_irot_imir(angle, mirror);
    }

    let exif_meta = info
        .exif
        .as_deref()
        .map(extract_exif_from_raw)
        .unwrap_or_default();

    let source_profile = if let Some(icc_bytes) = info.icc_profile.as_deref()
        && let Ok(prof) = IccProfile::from_bytes(icc_bytes)
    {
        SourceProfile::Icc(prof)
    } else {
        resolve_cicp_and_tonemap(
            info.color_primaries.0,
            info.transfer_characteristics.0,
            &mut rgba_buf,
        )
    };

    let has_alpha = info.has_alpha || desc.layout().has_alpha();
    let bit_depth = info.bit_depth.max(8);

    Ok(DecodedImage {
        pixels: DecodedPixels::Rgba16(rgba_buf),
        has_alpha,
        bit_depth_per_channel: bit_depth,
        format: ImageFormatKind::Avif,
        profile_name: source_profile.display_name(),
        source_profile,
        exif_orientation: if angle != 0 || mirror.is_some() {
            1
        } else {
            exif_meta.orientation
        },
        camera_model: exif_meta.camera_model,
        exposure_info: exif_meta.exposure_info,
    })
}

fn convert_pixel_bytes_to_rgba16(
    raw: &[u8],
    pixels: usize,
    chan_bytes: usize,
    is_float: bool,
    channels: usize,
    has_alpha: bool,
) -> Option<Vec<u16>> {
    if channels == 0 || channels > 4 {
        return None;
    }
    let expected = pixels.checked_mul(channels)?.checked_mul(chan_bytes)?;
    if raw.len() < expected {
        return None;
    }
    let mut out = Vec::with_capacity(pixels.checked_mul(4)?);

    match (chan_bytes, is_float, channels, has_alpha) {
        (1, false, 3, _) => {
            for px in raw[..expected].as_chunks::<3>().0 {
                out.push(u16::from(px[0]) * 257);
                out.push(u16::from(px[1]) * 257);
                out.push(u16::from(px[2]) * 257);
                out.push(u16::MAX);
            }
        }
        (1, false, 4, true) => {
            for px in raw[..expected].as_chunks::<4>().0 {
                out.push(u16::from(px[0]) * 257);
                out.push(u16::from(px[1]) * 257);
                out.push(u16::from(px[2]) * 257);
                out.push(u16::from(px[3]) * 257);
            }
        }
        (1, false, 1, _) => {
            for &g in &raw[..expected] {
                let g16 = u16::from(g) * 257;
                out.extend_from_slice(&[g16, g16, g16, u16::MAX]);
            }
        }
        (1, false, 2, true) => {
            for px in raw[..expected].as_chunks::<2>().0 {
                let g16 = u16::from(px[0]) * 257;
                out.extend_from_slice(&[g16, g16, g16, u16::from(px[1]) * 257]);
            }
        }
        (2, false, 3, _) => {
            for px in raw[..expected].as_chunks::<6>().0 {
                out.push(u16::from_ne_bytes([px[0], px[1]]));
                out.push(u16::from_ne_bytes([px[2], px[3]]));
                out.push(u16::from_ne_bytes([px[4], px[5]]));
                out.push(u16::MAX);
            }
        }
        (2, false, 4, true) => {
            for px in raw[..expected].as_chunks::<8>().0 {
                out.push(u16::from_ne_bytes([px[0], px[1]]));
                out.push(u16::from_ne_bytes([px[2], px[3]]));
                out.push(u16::from_ne_bytes([px[4], px[5]]));
                out.push(u16::from_ne_bytes([px[6], px[7]]));
            }
        }
        (2, false, 1, _) => {
            for px in raw[..expected].as_chunks::<2>().0 {
                let g16 = u16::from_ne_bytes([px[0], px[1]]);
                out.extend_from_slice(&[g16, g16, g16, u16::MAX]);
            }
        }
        (2, false, 2, true) => {
            for px in raw[..expected].as_chunks::<4>().0 {
                let g16 = u16::from_ne_bytes([px[0], px[1]]);
                let a16 = u16::from_ne_bytes([px[2], px[3]]);
                out.extend_from_slice(&[g16, g16, g16, a16]);
            }
        }
        (4, true, 3, _) => {
            for px in raw[..expected].as_chunks::<12>().0 {
                let f = |o: usize| {
                    f32::from_ne_bytes([px[o], px[o + 1], px[o + 2], px[o + 3]]).clamp(0.0, 1.0)
                        * 65535.0
                };
                out.push(f(0).round() as u16);
                out.push(f(4).round() as u16);
                out.push(f(8).round() as u16);
                out.push(u16::MAX);
            }
        }
        (4, true, 4, true) => {
            for px in raw[..expected].as_chunks::<16>().0 {
                let f = |o: usize| {
                    f32::from_ne_bytes([px[o], px[o + 1], px[o + 2], px[o + 3]]).clamp(0.0, 1.0)
                        * 65535.0
                };
                out.push(f(0).round() as u16);
                out.push(f(4).round() as u16);
                out.push(f(8).round() as u16);
                out.push(f(12).round() as u16);
            }
        }
        _ => return None,
    }
    Some(out)
}
