//! Pure-Rust JPEG XL decoder powered by `jxl-oxide` (multithreaded via `rayon`).
//! Preserves 16-bit precision, alpha channels, wide-gamut color encodings, embedded ICC profiles,
//! Grayscale/CMYK profiles, and HDR PQ/HLG tone mapping.

use crate::cicp::resolve_cicp_and_tonemap;
use crate::formats::ImageFormatKind;
use crate::{CodecError, DecodedImage, DecodedPixels, extract_exif_from_raw};
use jxl_oxide::{JxlImage, PixelFormat};
use lumaview_cms::{IccProfile, RgbaBuffer16, SourceProfile};
use rayon::prelude::*;
use std::io::Cursor;

pub fn decode_jxl(bytes: &[u8], source_label: &str) -> Result<DecodedImage, CodecError> {
    let image = JxlImage::builder()
        .read(Cursor::new(bytes))
        .map_err(|e| CodecError::Decode {
            path: source_label.to_string(),
            reason: e.to_string(),
        })?;

    let header = image.image_header();
    let width = image.width();
    let height = image.height();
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

    let bit_depth = header.metadata.bit_depth.bits_per_sample().clamp(8, 16) as u8;
    let orientation = header.metadata.orientation.clamp(1, 8) as u8;
    let pixel_format = image.pixel_format();
    let has_alpha = pixel_format.has_alpha();
    let rendered_icc = image.rendered_icc();
    let rendered_cicp = image.rendered_cicp();

    let exif_meta = match image.aux_boxes().first_exif() {
        Ok(jxl_oxide::AuxBoxData::Data(ex)) => extract_exif_from_raw(ex.payload()),
        _ => crate::ExifSummary {
            orientation: 1,
            ..Default::default()
        },
    };

    let render = image.render_frame(0).map_err(|e| CodecError::Decode {
        path: source_label.to_string(),
        reason: e.to_string(),
    })?;

    // `jxl-oxide`'s `image_all_channels()` applies the JXL header orientation automatically.
    let fb = render.image_all_channels();
    let out_w = fb.width() as u32;
    let out_h = fb.height() as u32;
    let channels = fb.channels();
    let src = fb.buf();

    let icc_profile = IccProfile::from_bytes(&rendered_icc).ok();

    match pixel_format {
        PixelFormat::Cmyk | PixelFormat::Cmyka if channels >= 4 => {
            let mut cmyk = vec![0u16; (out_w as usize) * (out_h as usize) * 4];
            cmyk.par_chunks_exact_mut(4)
                .enumerate()
                .for_each(|(i, dst)| {
                    let base = i * channels;
                    if let Some(s) = src.get(base..base + 4) {
                        for c in 0..4 {
                            dst[c] = (s[c].clamp(0.0, 1.0) * 65535.0).round() as u16;
                        }
                    }
                });
            let source_profile = match icc_profile {
                Some(p) => SourceProfile::Icc(p),
                None => SourceProfile::ImplicitSrgb,
            };
            Ok(DecodedImage {
                pixels: DecodedPixels::Cmyk16 {
                    width: out_w,
                    height: out_h,
                    data: cmyk,
                },
                has_alpha: false,
                bit_depth_per_channel: bit_depth,
                format: ImageFormatKind::Jxl,
                profile_name: source_profile.display_name(),
                source_profile,
                exif_orientation: orientation,
                camera_model: exif_meta.camera_model,
                exposure_info: exif_meta.exposure_info,
            })
        }
        PixelFormat::Gray | PixelFormat::Graya if channels >= 1 => {
            let mut ga = vec![0u16; (out_w as usize) * (out_h as usize) * 2];
            ga.par_chunks_exact_mut(2).enumerate().for_each(|(i, dst)| {
                let base = i * channels;
                let g = src.get(base).copied().unwrap_or(0.0);
                let a = if has_alpha && channels >= 2 {
                    src.get(base + 1).copied().unwrap_or(1.0)
                } else {
                    1.0
                };
                dst[0] = (g.clamp(0.0, 1.0) * 65535.0).round() as u16;
                dst[1] = (a.clamp(0.0, 1.0) * 65535.0).round() as u16;
            });
            let source_profile = match icc_profile {
                Some(p) => SourceProfile::Icc(p),
                None => SourceProfile::ImplicitSrgb,
            };
            Ok(DecodedImage {
                pixels: DecodedPixels::GrayAlpha16 {
                    width: out_w,
                    height: out_h,
                    data: ga,
                },
                has_alpha,
                bit_depth_per_channel: bit_depth,
                format: ImageFormatKind::Jxl,
                profile_name: source_profile.display_name(),
                source_profile,
                exif_orientation: orientation,
                camera_model: exif_meta.camera_model,
                exposure_info: exif_meta.exposure_info,
            })
        }
        _ => {
            let mut rgba = vec![0u16; (out_w as usize) * (out_h as usize) * 4];
            rgba.par_chunks_exact_mut(4)
                .enumerate()
                .for_each(|(i, dst)| {
                    let base = i * channels;
                    let r = src.get(base).copied().unwrap_or(0.0);
                    let g = src.get(base + 1).copied().unwrap_or(r);
                    let b = src.get(base + 2).copied().unwrap_or(r);
                    let a = if has_alpha && channels >= 4 {
                        src.get(base + 3).copied().unwrap_or(1.0)
                    } else {
                        1.0
                    };
                    dst[0] = (r.clamp(0.0, 1.0) * 65535.0).round() as u16;
                    dst[1] = (g.clamp(0.0, 1.0) * 65535.0).round() as u16;
                    dst[2] = (b.clamp(0.0, 1.0) * 65535.0).round() as u16;
                    dst[3] = (a.clamp(0.0, 1.0) * 65535.0).round() as u16;
                });

            let mut rgba_buf =
                RgbaBuffer16::from_raw(out_w, out_h, rgba).map_err(|e| CodecError::Decode {
                    path: source_label.to_string(),
                    reason: e.to_string(),
                })?;

            // Prefer CICP when available for HDR PQ/HLG tone mapping; otherwise use rendered_icc().
            let source_profile = if let Some([p, t, _, _]) = rendered_cicp
                && matches!(t, 16 | 18)
            {
                resolve_cicp_and_tonemap(p, t, &mut rgba_buf)
            } else if let Some(prof) = icc_profile {
                SourceProfile::Icc(prof)
            } else if let Some([p, t, _, _]) = rendered_cicp {
                resolve_cicp_and_tonemap(p, t, &mut rgba_buf)
            } else {
                SourceProfile::ImplicitSrgb
            };

            Ok(DecodedImage {
                pixels: DecodedPixels::Rgba16(rgba_buf),
                has_alpha,
                bit_depth_per_channel: bit_depth,
                format: ImageFormatKind::Jxl,
                profile_name: source_profile.display_name(),
                source_profile,
                exif_orientation: orientation,
                camera_model: exif_meta.camera_model,
                exposure_info: exif_meta.exposure_info,
            })
        }
    }
}
