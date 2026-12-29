//! Pure-Rust image decoding facade for LumaView.
//!
//! Supported formats (strictly excluding camera RAW files):
//! AVIF (`zenavif`), JPEG XL (`jxl-oxide`), JPEG, PNG (8/16-bit), TIFF (8/16-bit),
//! WebP, BMP, GIF, and QOI.
#![forbid(unsafe_code)]
#![cfg_attr(
    not(test),
    deny(
        clippy::unwrap_used,
        clippy::expect_used,
        clippy::panic,
        clippy::unimplemented,
        clippy::todo,
        clippy::unreachable
    )
)]

mod avif;
mod cicp;
pub mod formats;
mod jxl;
mod standard;

pub use formats::{ImageFormatKind, is_raw_content, is_raw_extension, is_supported_candidate_path};

use lumaview_cms::{
    DisplayColorSpace, RgbaBuffer16, SourceProfile, transform_cmyk16_to_display,
    transform_gray16_to_display, transform_rgba16_in_place, transform_rgba16_to_display,
};
use std::io::Cursor;
use std::path::Path;
use thiserror::Error;

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum CodecError {
    #[error("failed to read '{path}': {reason}")]
    Io { path: String, reason: String },
    #[error("RAW image format is not supported by LumaView: '{path}'")]
    UnsupportedRawFormat { path: String },
    #[error("unsupported image format: {0}")]
    UnsupportedFormat(String),
    #[error("image dimensions {width}x{height} are outside supported bounds")]
    UnsupportedDimensions { width: u32, height: u32 },
    #[error("failed to decode '{path}': {reason}")]
    Decode { path: String, reason: String },
}

/// Decoded 16-bit source pixels retained in their native color model so monitor
/// color-space changes can re-transform in RAM without re-reading the file.
#[derive(Debug, Clone)]
pub enum DecodedPixels {
    Rgba16(RgbaBuffer16),
    GrayAlpha16 {
        width: u32,
        height: u32,
        data: Vec<u16>,
    },
    Cmyk16 {
        width: u32,
        height: u32,
        data: Vec<u16>,
    },
}

impl DecodedPixels {
    pub fn dimensions(&self) -> (u32, u32) {
        match self {
            Self::Rgba16(buf) => (buf.width, buf.height),
            Self::GrayAlpha16 { width, height, .. } | Self::Cmyk16 { width, height, .. } => {
                (*width, *height)
            }
        }
    }

    pub fn byte_len(&self) -> usize {
        let len = match self {
            Self::Rgba16(buf) => buf.data.len(),
            Self::GrayAlpha16 { data, .. } | Self::Cmyk16 { data, .. } => data.len(),
        };
        len.saturating_mul(std::mem::size_of::<u16>())
    }
}

/// Full 16-bit decoded image plus extracted color-profile and EXIF metadata.
#[derive(Debug, Clone)]
pub struct DecodedImage {
    pub pixels: DecodedPixels,
    pub has_alpha: bool,
    pub bit_depth_per_channel: u8,
    pub format: ImageFormatKind,
    pub source_profile: SourceProfile,
    pub profile_name: String,
    pub exif_orientation: u8,
    pub camera_model: Option<String>,
    pub exposure_info: Option<String>,
}

impl DecodedImage {
    #[inline]
    pub fn width(&self) -> u32 {
        self.pixels.dimensions().0
    }

    #[inline]
    pub fn height(&self) -> u32 {
        self.pixels.dimensions().1
    }

    /// Converts this source image directly into `target` (`DisplayColorSpace`) in 16-bit RGBA
    /// via `liblcms2`, preserving straight 16-bit alpha verbatim.
    #[must_use]
    pub fn to_display_rgba16(&self, target: DisplayColorSpace) -> RgbaBuffer16 {
        let icc = match &self.source_profile {
            SourceProfile::Icc(p) => Some(p),
            _ => None,
        };
        match &self.pixels {
            DecodedPixels::Rgba16(buf) => {
                transform_rgba16_to_display(buf, &self.source_profile, target)
            }
            DecodedPixels::GrayAlpha16 {
                width,
                height,
                data,
            } => transform_gray16_to_display(*width, *height, data, icc, target)
                .unwrap_or_else(|_| fallback_1x1()),
            DecodedPixels::Cmyk16 {
                width,
                height,
                data,
            } => transform_cmyk16_to_display(*width, *height, data, icc, target)
                .unwrap_or_else(|_| fallback_1x1()),
        }
    }

    /// Consumes this source image and converts it directly into `target` (`DisplayColorSpace`)
    /// in place with zero full-buffer clone for RGBA16 images.
    #[must_use]
    pub fn into_display_rgba16(self, target: DisplayColorSpace) -> RgbaBuffer16 {
        let icc = match &self.source_profile {
            SourceProfile::Icc(p) => Some(p),
            _ => None,
        };
        match self.pixels {
            DecodedPixels::Rgba16(mut buf) => {
                transform_rgba16_in_place(&mut buf, &self.source_profile, target);
                buf
            }
            DecodedPixels::GrayAlpha16 {
                width,
                height,
                data,
            } => transform_gray16_to_display(width, height, &data, icc, target)
                .unwrap_or_else(|_| fallback_1x1()),
            DecodedPixels::Cmyk16 {
                width,
                height,
                data,
            } => transform_cmyk16_to_display(width, height, &data, icc, target)
                .unwrap_or_else(|_| fallback_1x1()),
        }
    }
}

fn fallback_1x1() -> RgbaBuffer16 {
    RgbaBuffer16::from_raw(1, 1, vec![0, 0, 0, u16::MAX]).unwrap_or(RgbaBuffer16 {
        width: 1,
        height: 1,
        data: vec![0, 0, 0, u16::MAX],
    })
}

#[derive(Debug)]
pub(crate) struct ExifSummary {
    pub orientation: u8,
    pub camera_model: Option<String>,
    pub exposure_info: Option<String>,
}

impl Default for ExifSummary {
    fn default() -> Self {
        Self {
            orientation: 1,
            camera_model: None,
            exposure_info: None,
        }
    }
}

pub(crate) fn extract_exif_from_container(bytes: &[u8]) -> ExifSummary {
    let reader = exif::Reader::new();
    let Ok(exif_data) = reader.read_from_container(&mut Cursor::new(bytes)) else {
        return ExifSummary::default();
    };
    summarize_exif(&exif_data)
}

pub(crate) fn extract_exif_from_raw(raw: &[u8]) -> ExifSummary {
    let reader = exif::Reader::new();
    let payload = raw.strip_prefix(b"Exif\0\0").unwrap_or(raw);
    let parsed = reader
        .read_raw(payload.to_vec())
        .or_else(|_| reader.read_from_container(&mut Cursor::new(raw)));
    let Ok(exif_data) = parsed else {
        return ExifSummary::default();
    };
    summarize_exif(&exif_data)
}

fn summarize_exif(exif_data: &exif::Exif) -> ExifSummary {
    let orientation = exif_data
        .get_field(exif::Tag::Orientation, exif::In::PRIMARY)
        .and_then(|f| f.value.get_uint(0))
        .and_then(|v| u8::try_from(v).ok())
        .filter(|&v| (1..=8).contains(&v))
        .unwrap_or(1);

    let camera_model = exif_data
        .get_field(exif::Tag::Model, exif::In::PRIMARY)
        .map(|f| {
            f.display_value()
                .to_string()
                .trim_matches('"')
                .trim()
                .to_string()
        })
        .filter(|s| !s.is_empty());

    let mut exp_parts = Vec::new();
    if let Some(f) = exif_data.get_field(exif::Tag::FocalLength, exif::In::PRIMARY) {
        exp_parts.push(f.display_value().with_unit(exif_data).to_string());
    }
    if let Some(f) = exif_data.get_field(exif::Tag::FNumber, exif::In::PRIMARY) {
        exp_parts.push(format!("f/{}", f.display_value()));
    }
    if let Some(f) = exif_data.get_field(exif::Tag::ExposureTime, exif::In::PRIMARY) {
        exp_parts.push(f.display_value().with_unit(exif_data).to_string());
    }
    if let Some(f) = exif_data.get_field(exif::Tag::PhotographicSensitivity, exif::In::PRIMARY) {
        exp_parts.push(format!("ISO {}", f.display_value()));
    }
    let exposure_info = if exp_parts.is_empty() {
        None
    } else {
        Some(exp_parts.join(" · "))
    };

    ExifSummary {
        orientation,
        camera_model,
        exposure_info,
    }
}

/// Loads and generates a color-managed thumbnail (`max(w, h) <= max_edge`) by downsampling
/// before running `liblcms2`, avoiding full-megapixel 16-bit allocation and CMS work.
pub fn load_thumbnail_file(
    path: impl AsRef<Path>,
    max_edge: u32,
    target: DisplayColorSpace,
) -> Result<RgbaBuffer16, CodecError> {
    let p = path.as_ref();
    let label = p.display().to_string();

    if let Some(ext) = p.extension().and_then(|e| e.to_str())
        && is_raw_extension(ext)
    {
        return Err(CodecError::UnsupportedRawFormat { path: label });
    }

    let bytes = std::fs::read(p).map_err(|e| CodecError::Io {
        path: label.clone(),
        reason: e.to_string(),
    })?;
    if is_raw_content(&bytes) {
        return Err(CodecError::UnsupportedRawFormat { path: label });
    }

    let format = formats::sniff_format(&bytes)
        .or_else(|| {
            p.extension()
                .and_then(|e| e.to_str())
                .and_then(ImageFormatKind::from_extension)
        })
        .ok_or_else(|| CodecError::UnsupportedFormat(label.clone()))?;

    match format {
        ImageFormatKind::Avif => {
            let decoded = avif::decode_avif(&bytes, &label)?;
            Ok(downsample_decoded_then_cms(decoded, max_edge, target))
        }
        ImageFormatKind::Jxl => {
            let decoded = jxl::decode_jxl(&bytes, &label)?;
            Ok(downsample_decoded_then_cms(decoded, max_edge, target))
        }
        _ => standard::decode_standard_thumbnail(&bytes, format, &label, max_edge, target),
    }
}

fn downsample_decoded_then_cms(
    decoded: DecodedImage,
    max_edge: u32,
    target: DisplayColorSpace,
) -> RgbaBuffer16 {
    match decoded.pixels {
        DecodedPixels::Rgba16(buf) => {
            let mut small = buf.downsample_box_16(max_edge);
            transform_rgba16_in_place(&mut small, &decoded.source_profile, target);
            small
        }
        _ => decoded
            .into_display_rgba16(target)
            .downsample_box_16(max_edge),
    }
}

/// Loads and decodes a non-RAW image file into 16-bit source pixels + color profile.
pub fn load_image_file(path: impl AsRef<Path>) -> Result<DecodedImage, CodecError> {
    let p = path.as_ref();
    let label = p.display().to_string();

    if let Some(ext) = p.extension().and_then(|e| e.to_str())
        && is_raw_extension(ext)
    {
        return Err(CodecError::UnsupportedRawFormat { path: label });
    }

    let bytes = std::fs::read(p).map_err(|e| CodecError::Io {
        path: label.clone(),
        reason: e.to_string(),
    })?;
    decode_image_bytes(&bytes, &label)
}

/// Decodes a non-RAW image from an in-memory byte slice, performing magic-byte sniffing
/// and strict RAW header/TIFF-CFA rejection.
pub fn decode_image_bytes(bytes: &[u8], source_label: &str) -> Result<DecodedImage, CodecError> {
    if is_raw_content(bytes) {
        return Err(CodecError::UnsupportedRawFormat {
            path: source_label.to_string(),
        });
    }

    let format = formats::sniff_format(bytes)
        .or_else(|| {
            Path::new(source_label)
                .extension()
                .and_then(|e| e.to_str())
                .and_then(ImageFormatKind::from_extension)
        })
        .ok_or_else(|| CodecError::UnsupportedFormat(source_label.to_string()))?;

    match format {
        ImageFormatKind::Avif => avif::decode_avif(bytes, source_label),
        ImageFormatKind::Jxl => jxl::decode_jxl(bytes, source_label),
        _ => standard::decode_standard(bytes, format, source_label),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use lumaview_cms::{CicpPrimaries, CicpTransfer, IccProfile};

    #[test]
    fn rejects_all_common_raw_extensions_and_disguised_dng_tiff() {
        for ext in [
            "cr2", "CR3", "nef", "arw", "dng", "RAF", "orf", "rw2", "pef", "srw",
        ] {
            assert!(
                is_raw_extension(ext),
                "expected {ext} to be rejected as RAW"
            );
            let p = Path::new("/tmp").join(format!("photo.{ext}"));
            assert!(!is_supported_candidate_path(&p));
        }

        // Minimal little-endian TIFF containing DNGVersion tag 0xC612.
        let mut fake_dng = b"II*\0\x08\0\0\0".to_vec();
        fake_dng.extend_from_slice(&1u16.to_le_bytes()); // 1 IFD entry
        fake_dng.extend_from_slice(&0xC612u16.to_le_bytes()); // DNGVersion
        fake_dng.extend_from_slice(&1u16.to_le_bytes()); // BYTE
        fake_dng.extend_from_slice(&4u32.to_le_bytes());
        fake_dng.extend_from_slice(&[1, 4, 0, 0]);
        fake_dng.extend_from_slice(&0u32.to_le_bytes());
        assert!(is_raw_content(&fake_dng));
        assert!(matches!(
            decode_image_bytes(&fake_dng, "disguised.tif"),
            Err(CodecError::UnsupportedRawFormat { .. })
        ));

        // Minimal TIFF containing PhotometricInterpretation = 32803 (CFA).
        let mut fake_cfa = b"II*\0\x08\0\0\0".to_vec();
        fake_cfa.extend_from_slice(&1u16.to_le_bytes());
        fake_cfa.extend_from_slice(&262u16.to_le_bytes());
        fake_cfa.extend_from_slice(&3u16.to_le_bytes()); // SHORT
        fake_cfa.extend_from_slice(&1u32.to_le_bytes());
        fake_cfa.extend_from_slice(&32803u16.to_le_bytes());
        fake_cfa.extend_from_slice(&0u16.to_le_bytes());
        fake_cfa.extend_from_slice(&0u32.to_le_bytes());
        assert!(is_raw_content(&fake_cfa));
        assert!(matches!(
            decode_image_bytes(&fake_cfa, "cfa.tiff"),
            Err(CodecError::UnsupportedRawFormat { .. })
        ));

        // Canon CR3 magic bytes.
        let cr3 = b"\x00\x00\x00\x18ftypcrx \x00\x00\x00\x00crx ";
        assert!(is_raw_content(cr3));
    }

    #[test]
    fn decodes_16bit_png_and_tiff_and_webp_and_bmp_and_qoi() {
        let dir = tempfile::tempdir().unwrap();
        let rgba16_data = vec![
            65_535u16, 0, 0, 32_768, 0, 65_535, 0, 65_535, 0, 0, 65_535, 65_535, 32_768, 32_768,
            32_768, 16_384,
        ];
        let img =
            image::ImageBuffer::<image::Rgba<u16>, Vec<u16>>::from_raw(2, 2, rgba16_data).unwrap();

        let png_path = dir.path().join("t.png");
        img.save_with_format(&png_path, image::ImageFormat::Png)
            .unwrap();
        let decoded_png = load_image_file(&png_path).unwrap();
        assert_eq!(decoded_png.format, ImageFormatKind::Png);
        assert_eq!(decoded_png.bit_depth_per_channel, 16);
        assert!(decoded_png.has_alpha);
        let disp = decoded_png.to_display_rgba16(DisplayColorSpace::Srgb);
        assert_eq!(disp.get_pixel(0, 0).unwrap().a, 32_768);
        assert_eq!(disp.get_pixel(0, 0).unwrap().r, 65_535);

        let tif_path = dir.path().join("t.tif");
        img.save_with_format(&tif_path, image::ImageFormat::Tiff)
            .unwrap();
        let decoded_tif = load_image_file(&tif_path).unwrap();
        assert_eq!(decoded_tif.format, ImageFormatKind::Tiff);
        assert_eq!(decoded_tif.bit_depth_per_channel, 16);

        let rgb8 = image::DynamicImage::ImageRgba16(img).to_rgb8();
        for (name, fmt, expected) in [
            ("t.jpg", image::ImageFormat::Jpeg, ImageFormatKind::Jpeg),
            ("t.webp", image::ImageFormat::WebP, ImageFormatKind::Webp),
            ("t.bmp", image::ImageFormat::Bmp, ImageFormatKind::Bmp),
            ("t.gif", image::ImageFormat::Gif, ImageFormatKind::Gif),
            ("t.qoi", image::ImageFormat::Qoi, ImageFormatKind::Qoi),
        ] {
            let path = dir.path().join(name);
            rgb8.save_with_format(&path, fmt).unwrap();
            let decoded = load_image_file(&path).unwrap();
            assert_eq!(decoded.format, expected);
            assert_eq!((decoded.width(), decoded.height()), (2, 2));
        }
    }

    #[test]
    fn decodes_png_with_cicp_display_p3_chunk_correctly() {
        // Encode a pure green 2x2 PNG with a cICP chunk (Display P3 = 12, sRGB = 13).
        let mut png_bytes = Vec::new();
        {
            let mut encoder = png::Encoder::new(&mut png_bytes, 2, 2);
            encoder.set_color(png::ColorType::Rgb);
            encoder.set_depth(png::BitDepth::Eight);
            let mut writer = encoder.write_header().unwrap();
            writer
                .write_chunk(png::chunk::ChunkType(*b"cICP"), &[12, 13, 0, 1])
                .unwrap();
            writer
                .write_image_data(&[0, 255, 0, 0, 255, 0, 0, 255, 0, 0, 255, 0])
                .unwrap();
        }

        let decoded = decode_image_bytes(&png_bytes, "p3.png").unwrap();
        assert!(matches!(
            decoded.source_profile,
            SourceProfile::Cicp {
                primaries: CicpPrimaries::DisplayP3,
                transfer: CicpTransfer::Srgb,
                ..
            }
        ));
        let p3_out = decoded.to_display_rgba16(DisplayColorSpace::DisplayP3);
        let px = p3_out.get_pixel(0, 0).unwrap();
        assert!(
            px.g > 65_000 && px.r < 100,
            "expected pure P3 green, got {px:?}"
        );

        let rec_out = decoded.to_display_rgba16(DisplayColorSpace::Rec2020Srgb);
        let px_rec = rec_out.get_pixel(0, 0).unwrap();
        assert!(
            px_rec.r > 10_000 && px_rec.g < 65_535,
            "expected P3->Rec2020 transform, got {px_rec:?}"
        );
    }

    #[test]
    fn decodes_minimal_jxl_codestream_with_jxl_oxide() {
        // Minimal valid 1x1 JPEG XL codestream from jxl-oxide crate docs.
        let jxl: &[u8] = &[
            0xff, 0x0a, 0x30, 0x54, 0x10, 0x09, 0x08, 0x06, 0x01, 0x00, 0x78, 0x00, 0x4b, 0x38,
            0x41, 0x3c, 0xb6, 0x3a, 0x51, 0xfe, 0x00, 0x47, 0x1e, 0xa0, 0x85, 0xb8, 0x27, 0x1a,
            0x48, 0x45, 0x84, 0x1b, 0x71, 0x4f, 0xa8, 0x3e, 0x8e, 0x30, 0x03, 0x92, 0x84, 0x01,
        ];
        let decoded = decode_image_bytes(jxl, "tiny.jxl").unwrap();
        assert_eq!(decoded.format, ImageFormatKind::Jxl);
        assert!(decoded.width() >= 1 && decoded.height() >= 1);
        let disp = decoded.to_display_rgba16(DisplayColorSpace::Srgb);
        assert_eq!(
            disp.pixel_count(),
            (decoded.width() * decoded.height()) as usize
        );
        let _ = IccProfile::srgb();
    }
}
