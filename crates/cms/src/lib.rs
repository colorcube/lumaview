//! Safe 16-bit display color management facade over LittleCMS 2 (`liblcms2`)
//! for LumaView.
//!
//! Performs single-stage `Source ICC / CICP -> Display handoff color space`
//! transformations in 16-bit RGBA, preserving straight alpha verbatim across
//! RGB, Grayscale, and CMYK source profiles.
#![deny(unsafe_code)]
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

pub mod buffer;
#[allow(unsafe_code)]
mod lcms2;
pub mod wayland_probe;

pub use buffer::{BufferError, Rgb8, Rgba16, RgbaBuffer16};
pub use wayland_probe::{
    DetectedMonitorGamut, WaylandColorDiagnostics, probe_wayland_color_management,
};

use rayon::prelude::*;
use std::sync::{Arc, Mutex, OnceLock};
use thiserror::Error;

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum CmsError {
    #[error("ICC profile data is truncated ({0} bytes)")]
    Truncated(usize),
    #[error("invalid ICC profile signature (expected 'acsp')")]
    BadSignature,
    #[error("liblcms2 rejected ICC profile")]
    InvalidProfile,
}

/// Target handoff color space declared on the Wayland `QOpenGLWindow` subsurface.
/// KWin (`wp_color_manager_v1`) maps this known space to each monitor's ICC profile.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
#[repr(u8)]
pub enum DisplayColorSpace {
    #[default]
    Srgb = 0,
    DisplayP3 = 1,
    AdobeRgb1998 = 2,
    /// BT.2020 primaries with sRGB transfer curve: covers 100% sRGB, 100% Display P3,
    /// and >99.9% Adobe RGB simultaneously when paired with a 10/16-bit surface.
    Rec2020Srgb = 3,
}

impl DisplayColorSpace {
    pub const ALL: [Self; 4] = [
        Self::Srgb,
        Self::DisplayP3,
        Self::AdobeRgb1998,
        Self::Rec2020Srgb,
    ];

    pub const fn from_u8(v: u8) -> Self {
        match v {
            1 => Self::DisplayP3,
            2 => Self::AdobeRgb1998,
            3 => Self::Rec2020Srgb,
            _ => Self::Srgb,
        }
    }

    pub const fn name(self) -> &'static str {
        match self {
            Self::Srgb => "sRGB IEC61966-2.1",
            Self::DisplayP3 => "Display P3",
            Self::AdobeRgb1998 => "Adobe RGB (1998)",
            Self::Rec2020Srgb => "Rec.2020 (sRGB TRC)",
        }
    }

    pub fn parse(name: &str) -> Option<Self> {
        match name.to_ascii_lowercase().as_str() {
            "srgb" => Some(Self::Srgb),
            "p3" | "display-p3" | "displayp3" => Some(Self::DisplayP3),
            "adobergb" | "adobe-rgb" | "adobe" => Some(Self::AdobeRgb1998),
            "rec2020" | "bt2020" | "rec.2020" => Some(Self::Rec2020Srgb),
            _ => None,
        }
    }

    fn lcms_profile(self) -> Option<&'static lcms2::ProfileHandle> {
        static SRGB: OnceLock<Option<lcms2::ProfileHandle>> = OnceLock::new();
        static P3: OnceLock<Option<lcms2::ProfileHandle>> = OnceLock::new();
        static ADOBE: OnceLock<Option<lcms2::ProfileHandle>> = OnceLock::new();
        static REC2020: OnceLock<Option<lcms2::ProfileHandle>> = OnceLock::new();

        match self {
            Self::Srgb => SRGB.get_or_init(lcms2::ProfileHandle::create_srgb).as_ref(),
            Self::DisplayP3 => P3
                .get_or_init(|| create_cicp_handle(CicpPrimaries::DisplayP3, CicpTransfer::Srgb))
                .as_ref(),
            Self::AdobeRgb1998 => ADOBE
                .get_or_init(|| {
                    let wp = lcms2::CmsCIExyY {
                        x: 0.3127,
                        y: 0.3290,
                        big_y: 1.0,
                    };
                    let primaries = lcms2::CmsCIExyYTriple {
                        red: lcms2::CmsCIExyY {
                            x: 0.6400,
                            y: 0.3300,
                            big_y: 1.0,
                        },
                        green: lcms2::CmsCIExyY {
                            x: 0.2100,
                            y: 0.7100,
                            big_y: 1.0,
                        },
                        blue: lcms2::CmsCIExyY {
                            x: 0.1500,
                            y: 0.0600,
                            big_y: 1.0,
                        },
                    };
                    lcms2::ProfileHandle::create_parametric_rgb(wp, primaries, 1, &[563.0 / 256.0])
                })
                .as_ref(),
            Self::Rec2020Srgb => REC2020
                .get_or_init(|| create_cicp_handle(CicpPrimaries::Bt2020, CicpTransfer::Srgb))
                .as_ref(),
        }
    }
}

/// Color model reported by an embedded ICC profile header.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ProfileColorModel {
    Rgb,
    Gray,
    Cmyk,
    Other,
}

/// Supported CICP/NCLX color primaries (ITU-T H.273).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum CicpPrimaries {
    Bt709,
    Bt470Bg,
    Bt601,
    Bt2020,
    DciP3,
    DisplayP3,
}

impl CicpPrimaries {
    pub const fn from_code(code: u8) -> Option<Self> {
        match code {
            1 => Some(Self::Bt709),
            5 => Some(Self::Bt470Bg),
            6 | 7 => Some(Self::Bt601),
            9 => Some(Self::Bt2020),
            11 => Some(Self::DciP3),
            12 => Some(Self::DisplayP3),
            _ => None,
        }
    }

    pub const fn name(self) -> &'static str {
        match self {
            Self::Bt709 => "sRGB / BT.709",
            Self::Bt470Bg => "BT.470BG (PAL)",
            Self::Bt601 => "BT.601 (SMPTE-C)",
            Self::Bt2020 => "BT.2020",
            Self::DciP3 => "DCI-P3",
            Self::DisplayP3 => "Display P3",
        }
    }

    fn chromaticities(self) -> (lcms2::CmsCIExyY, lcms2::CmsCIExyYTriple) {
        let d65 = lcms2::CmsCIExyY {
            x: 0.3127,
            y: 0.3290,
            big_y: 1.0,
        };
        let dci_wp = lcms2::CmsCIExyY {
            x: 0.3140,
            y: 0.3510,
            big_y: 1.0,
        };
        let p = |x, y| lcms2::CmsCIExyY { x, y, big_y: 1.0 };
        match self {
            Self::Bt709 => (
                d65,
                lcms2::CmsCIExyYTriple {
                    red: p(0.6400, 0.3300),
                    green: p(0.3000, 0.6000),
                    blue: p(0.1500, 0.0600),
                },
            ),
            Self::Bt470Bg => (
                d65,
                lcms2::CmsCIExyYTriple {
                    red: p(0.6400, 0.3300),
                    green: p(0.2900, 0.6000),
                    blue: p(0.1500, 0.0600),
                },
            ),
            Self::Bt601 => (
                d65,
                lcms2::CmsCIExyYTriple {
                    red: p(0.6300, 0.3400),
                    green: p(0.3100, 0.5950),
                    blue: p(0.1550, 0.0700),
                },
            ),
            Self::Bt2020 => (
                d65,
                lcms2::CmsCIExyYTriple {
                    red: p(0.7080, 0.2920),
                    green: p(0.1700, 0.7970),
                    blue: p(0.1310, 0.0460),
                },
            ),
            Self::DciP3 => (
                dci_wp,
                lcms2::CmsCIExyYTriple {
                    red: p(0.6800, 0.3200),
                    green: p(0.2650, 0.6900),
                    blue: p(0.1500, 0.0600),
                },
            ),
            Self::DisplayP3 => (
                d65,
                lcms2::CmsCIExyYTriple {
                    red: p(0.6800, 0.3200),
                    green: p(0.2650, 0.6900),
                    blue: p(0.1500, 0.0600),
                },
            ),
        }
    }
}

/// Supported SDR/linear CICP transfer characteristics (HDR PQ/HLG are tone-mapped before CMS).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum CicpTransfer {
    Srgb,
    Bt709,
    Gamma22,
    Gamma28,
    Linear,
}

impl CicpTransfer {
    pub const fn from_sdr_code(code: u8) -> Option<Self> {
        match code {
            1 | 6 | 14 | 15 => Some(Self::Bt709),
            4 => Some(Self::Gamma22),
            5 => Some(Self::Gamma28),
            8 => Some(Self::Linear),
            13 => Some(Self::Srgb),
            _ => None,
        }
    }

    pub const fn name(self) -> &'static str {
        match self {
            Self::Srgb => "sRGB",
            Self::Bt709 => "BT.709",
            Self::Gamma22 => "Gamma 2.2",
            Self::Gamma28 => "Gamma 2.8",
            Self::Linear => "Linear",
        }
    }
}

fn create_cicp_handle(
    primaries: CicpPrimaries,
    transfer: CicpTransfer,
) -> Option<lcms2::ProfileHandle> {
    if primaries == CicpPrimaries::Bt709 && transfer == CicpTransfer::Srgb {
        return lcms2::ProfileHandle::create_srgb();
    }
    let (wp, triple) = primaries.chromaticities();
    match transfer {
        CicpTransfer::Srgb => lcms2::ProfileHandle::create_parametric_rgb(
            wp,
            triple,
            4,
            &[2.4, 1.0 / 1.055, 0.055 / 1.055, 1.0 / 12.92, 0.04045],
        ),
        CicpTransfer::Bt709 => lcms2::ProfileHandle::create_parametric_rgb(
            wp,
            triple,
            4,
            &[1.0 / 0.45, 1.0 / 1.099, 0.099 / 1.099, 1.0 / 4.5, 0.081],
        ),
        CicpTransfer::Gamma22 => lcms2::ProfileHandle::create_parametric_rgb(wp, triple, 1, &[2.2]),
        CicpTransfer::Gamma28 => lcms2::ProfileHandle::create_parametric_rgb(wp, triple, 1, &[2.8]),
        CicpTransfer::Linear => lcms2::ProfileHandle::create_parametric_rgb(wp, triple, 1, &[1.0]),
    }
}

/// Thread-safe parsed ICC v2/v4 or synthetic CICP profile backed by `liblcms2`.
#[derive(Clone)]
pub struct IccProfile {
    description: String,
    model: ProfileColorModel,
    cache_key: u64,
    handle: Arc<lcms2::ProfileHandle>,
}

fn fnv1a_hash(tag: u8, bytes: &[u8]) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    let mut feed = |slice: &[u8]| {
        for &b in slice {
            h ^= u64::from(b);
            h = h.wrapping_mul(0x0100_0000_01b3);
        }
    };
    feed(&[tag]);
    feed(&(bytes.len() as u64).to_le_bytes());
    feed(bytes);
    h
}

fn builtin_srgb_profile() -> Option<&'static IccProfile> {
    static SRGB_PROF: OnceLock<Option<IccProfile>> = OnceLock::new();
    SRGB_PROF.get_or_init(IccProfile::srgb).as_ref()
}

impl std::fmt::Debug for IccProfile {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("IccProfile")
            .field("description", &self.description)
            .field("model", &self.model)
            .finish()
    }
}

impl IccProfile {
    /// Parses an ICC profile from bytes (RGB matrix/CLUT, Grayscale, or CMYK).
    pub fn from_bytes(bytes: &[u8]) -> Result<Self, CmsError> {
        if bytes.len() < 132 {
            return Err(CmsError::Truncated(bytes.len()));
        }
        if bytes.get(36..40) != Some(b"acsp") {
            return Err(CmsError::BadSignature);
        }
        let declared_len = u32::from_be_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]) as usize;
        let slice = if declared_len >= 132 && declared_len <= bytes.len() {
            &bytes[..declared_len]
        } else {
            bytes
        };
        let handle = lcms2::ProfileHandle::from_bytes(slice).ok_or(CmsError::InvalidProfile)?;
        let model = match handle.color_space_signature() {
            lcms2::CMS_SIG_RGB_DATA => ProfileColorModel::Rgb,
            lcms2::CMS_SIG_GRAY_DATA => ProfileColorModel::Gray,
            lcms2::CMS_SIG_CMYK_DATA => ProfileColorModel::Cmyk,
            _ => ProfileColorModel::Other,
        };
        let description = handle
            .description()
            .unwrap_or_else(|| String::from("ICC Profile"));
        Ok(Self {
            description,
            model,
            cache_key: fnv1a_hash(1, slice),
            handle: Arc::new(handle),
        })
    }

    /// Synthesizes a parametric RGB profile from CICP primaries and transfer curve.
    pub fn from_cicp_rgb(primaries: CicpPrimaries, transfer: CicpTransfer) -> Option<Self> {
        let handle = create_cicp_handle(primaries, transfer)?;
        let description = if transfer == CicpTransfer::Srgb {
            primaries.name().to_string()
        } else {
            format!("{} ({})", primaries.name(), transfer.name())
        };
        Some(Self {
            description,
            model: ProfileColorModel::Rgb,
            cache_key: fnv1a_hash(2, &[primaries as u8, transfer as u8]),
            handle: Arc::new(handle),
        })
    }

    /// Builtin sRGB IEC61966-2.1 profile.
    pub fn srgb() -> Option<Self> {
        let handle = lcms2::ProfileHandle::create_srgb()?;
        Some(Self {
            description: String::from("sRGB IEC61966-2.1"),
            model: ProfileColorModel::Rgb,
            cache_key: fnv1a_hash(3, b"srgb"),
            handle: Arc::new(handle),
        })
    }

    pub fn description(&self) -> &str {
        &self.description
    }

    pub fn color_model(&self) -> ProfileColorModel {
        self.model
    }

    pub fn is_matrix_shaper(&self) -> bool {
        self.handle.is_matrix_shaper()
    }

    #[cfg(test)]
    pub(crate) fn to_bytes(&self) -> Option<Vec<u8>> {
        self.handle.to_bytes()
    }
}

/// Source color space description attached to a decoded image.
#[derive(Debug, Clone)]
pub enum SourceProfile {
    /// Untagged image — treated as sRGB IEC61966-2.1.
    ImplicitSrgb,
    /// Embedded ICC v2/v4 profile (RGB, Gray, or CMYK).
    Icc(IccProfile),
    /// Synthesized from container CICP/NCLX code points.
    Cicp {
        primaries: CicpPrimaries,
        transfer: CicpTransfer,
        profile: IccProfile,
        hdr_tone_mapped: bool,
    },
}

impl SourceProfile {
    pub fn display_name(&self) -> String {
        match self {
            Self::ImplicitSrgb => String::from("sRGB IEC61966-2.1 (untagged)"),
            Self::Icc(p) => p.description().to_string(),
            Self::Cicp {
                profile,
                hdr_tone_mapped: true,
                ..
            } => format!("{} (HDR→SDR)", profile.description()),
            Self::Cicp { profile, .. } => profile.description().to_string(),
        }
    }

    fn icc_profile(&self) -> Option<&IccProfile> {
        match self {
            Self::ImplicitSrgb => None,
            Self::Icc(p) => Some(p),
            Self::Cicp { profile, .. } => Some(profile),
        }
    }
}

/// Checks a small 9³ RGB grid to skip no-op transforms when source and destination match.
fn transform_is_near_identity(xform: &lcms2::TransformHandle) -> bool {
    const STEPS: u32 = 8;
    const MAX_DIFF_U16: i32 = 16;
    let level = |i: u32| u16::try_from(i * 65_535 / STEPS).unwrap_or(u16::MAX);
    for r in 0..=STEPS {
        for g in 0..=STEPS {
            for b in 0..=STEPS {
                let px = [level(r), level(g), level(b), u16::MAX];
                let out = xform.transform_pixel_rgba16(px);
                for (i, o) in px[..3].iter().copied().zip(out[..3].iter().copied()) {
                    if (i32::from(i) - i32::from(o)).abs() > MAX_DIFF_U16 {
                        return false;
                    }
                }
            }
        }
    }
    true
}

struct CachedRgbaTransform {
    src_key: u64,
    target: DisplayColorSpace,
    is_identity: bool,
    xform: Arc<lcms2::TransformHandle>,
}

fn get_or_create_rgba16_transform(
    src_icc: &IccProfile,
    target: DisplayColorSpace,
) -> Option<(bool, Arc<lcms2::TransformHandle>)> {
    static RGBA_XFORM_CACHE: OnceLock<Mutex<Vec<CachedRgbaTransform>>> = OnceLock::new();
    const MAX_CACHE: usize = 24;

    let cache = RGBA_XFORM_CACHE.get_or_init(|| Mutex::new(Vec::new()));
    if let Ok(guard) = cache.lock()
        && let Some(entry) = guard
            .iter()
            .find(|e| e.src_key == src_icc.cache_key && e.target == target)
    {
        return Some((entry.is_identity, Arc::clone(&entry.xform)));
    }

    let dst_handle = target.lcms_profile()?;
    let intent = if src_icc.is_matrix_shaper() {
        lcms2::INTENT_RELATIVE_COLORIMETRIC
    } else {
        lcms2::INTENT_PERCEPTUAL
    };
    let xf = lcms2::TransformHandle::new(
        &src_icc.handle,
        lcms2::TYPE_RGBA_16,
        dst_handle,
        lcms2::TYPE_RGBA_16,
        intent,
        true,
    )?;
    let is_identity = transform_is_near_identity(&xf);
    let xform = Arc::new(xf);
    if let Ok(mut guard) = cache.lock() {
        if guard.len() >= MAX_CACHE {
            guard.remove(0);
        }
        guard.push(CachedRgbaTransform {
            src_key: src_icc.cache_key,
            target,
            is_identity,
            xform: Arc::clone(&xform),
        });
    }
    Some((is_identity, xform))
}

/// In-place single-stage 16-bit transformation from `src_profile` directly into `target`
/// (`DisplayColorSpace`) using `liblcms2` `TYPE_RGBA_16` + `CMS_FLAGS_COPY_ALPHA`.
/// Zero buffer clone and zero per-chunk scratch allocations.
pub fn transform_rgba16_in_place(
    buf: &mut RgbaBuffer16,
    src_profile: &SourceProfile,
    target: DisplayColorSpace,
) {
    if matches!(src_profile, SourceProfile::ImplicitSrgb) && target == DisplayColorSpace::Srgb {
        return;
    }
    let src_icc = match src_profile.icc_profile() {
        Some(p) => p,
        None => {
            let Some(srgb) = builtin_srgb_profile() else {
                return;
            };
            srgb
        }
    };
    if src_icc.color_model() != ProfileColorModel::Rgb {
        return;
    }
    let Some((is_identity, xform)) = get_or_create_rgba16_transform(src_icc, target) else {
        return;
    };
    if is_identity {
        return;
    }
    const CHUNK_PIXELS: usize = 65_536;
    buf.data
        .par_chunks_mut(CHUNK_PIXELS * 4)
        .for_each(|rgba_chunk| {
            xform.transform_rgba16_in_place(rgba_chunk);
        });
}

/// Single-stage 16-bit transformation from a decoded RGBA16 image (in `src_profile`)
/// directly into `target` (`DisplayColorSpace`). Straight 16-bit alpha is preserved verbatim.
#[must_use]
pub fn transform_rgba16_to_display(
    src: &RgbaBuffer16,
    src_profile: &SourceProfile,
    target: DisplayColorSpace,
) -> RgbaBuffer16 {
    let mut out = src.clone();
    transform_rgba16_in_place(&mut out, src_profile, target);
    out
}

/// Converts a 16-bit grayscale+alpha buffer using an embedded Grayscale ICC profile directly
/// into `target` (`DisplayColorSpace`) `RgbaBuffer16`.
pub fn transform_gray16_to_display(
    width: u32,
    height: u32,
    gray_alpha16: &[u16],
    icc_profile: Option<&IccProfile>,
    target: DisplayColorSpace,
) -> Result<RgbaBuffer16, BufferError> {
    let pixels = (width as usize)
        .checked_mul(height as usize)
        .ok_or(BufferError::InvalidDimensions { width, height })?;
    let expected = pixels
        .checked_mul(2)
        .ok_or(BufferError::InvalidDimensions { width, height })?;
    if width == 0 || height == 0 || pixels > RgbaBuffer16::MAX_PIXELS {
        return Err(BufferError::InvalidDimensions { width, height });
    }
    if gray_alpha16.len() != expected {
        return Err(BufferError::LengthMismatch {
            width,
            height,
            expected,
            actual: gray_alpha16.len(),
        });
    }

    let xform = icc_profile
        .filter(|p| p.color_model() == ProfileColorModel::Gray)
        .and_then(|p| {
            let dst = target.lcms_profile()?;
            lcms2::TransformHandle::new(
                &p.handle,
                lcms2::TYPE_GRAY_16,
                dst,
                lcms2::TYPE_RGB_16,
                lcms2::INTENT_RELATIVE_COLORIMETRIC,
                false,
            )
        });

    let mut out = vec![0u16; pixels * 4];
    const CHUNK_PIXELS: usize = 16_384;
    out.par_chunks_mut(CHUNK_PIXELS * 4)
        .enumerate()
        .for_each(|(chunk_idx, dst_chunk)| {
            let start_px = chunk_idx * CHUNK_PIXELS;
            let count = dst_chunk.len() / 4;
            let src_slice = &gray_alpha16[start_px * 2..(start_px + count) * 2];
            if let Some(ref xf) = xform {
                let mut grays = Vec::with_capacity(count);
                for ga in src_slice.as_chunks::<2>().0 {
                    grays.push(ga[0]);
                }
                let mut rgb = vec![0u16; count * 3];
                xf.transform_gray16_to_rgb16(&grays, &mut rgb);
                for ((dst, rgb_px), ga) in dst_chunk
                    .as_chunks_mut::<4>()
                    .0
                    .iter_mut()
                    .zip(rgb.as_chunks::<3>().0)
                    .zip(src_slice.as_chunks::<2>().0)
                {
                    dst[0] = rgb_px[0];
                    dst[1] = rgb_px[1];
                    dst[2] = rgb_px[2];
                    dst[3] = ga[1];
                }
            } else {
                for (dst, ga) in dst_chunk
                    .as_chunks_mut::<4>()
                    .0
                    .iter_mut()
                    .zip(src_slice.as_chunks::<2>().0)
                {
                    dst[0] = ga[0];
                    dst[1] = ga[0];
                    dst[2] = ga[0];
                    dst[3] = ga[1];
                }
            }
        });

    RgbaBuffer16::from_raw(width, height, out)
}

/// Converts a 16-bit CMYK buffer directly into `target` (`DisplayColorSpace`) `RgbaBuffer16`
/// using the embedded CMYK ICC profile via `liblcms2`.
pub fn transform_cmyk16_to_display(
    width: u32,
    height: u32,
    cmyk16: &[u16],
    icc_profile: Option<&IccProfile>,
    target: DisplayColorSpace,
) -> Result<RgbaBuffer16, BufferError> {
    let pixels = (width as usize)
        .checked_mul(height as usize)
        .ok_or(BufferError::InvalidDimensions { width, height })?;
    let expected = pixels
        .checked_mul(4)
        .ok_or(BufferError::InvalidDimensions { width, height })?;
    if width == 0 || height == 0 || pixels > RgbaBuffer16::MAX_PIXELS {
        return Err(BufferError::InvalidDimensions { width, height });
    }
    if cmyk16.len() != expected {
        return Err(BufferError::LengthMismatch {
            width,
            height,
            expected,
            actual: cmyk16.len(),
        });
    }

    let xform = icc_profile
        .filter(|p| p.color_model() == ProfileColorModel::Cmyk)
        .and_then(|p| {
            let dst = target.lcms_profile()?;
            lcms2::TransformHandle::new(
                &p.handle,
                lcms2::TYPE_CMYK_16,
                dst,
                lcms2::TYPE_RGB_16,
                lcms2::INTENT_PERCEPTUAL,
                false,
            )
        });

    let mut out = vec![0u16; pixels * 4];
    const CHUNK_PIXELS: usize = 16_384;
    out.par_chunks_mut(CHUNK_PIXELS * 4)
        .enumerate()
        .for_each(|(chunk_idx, dst_chunk)| {
            let start_px = chunk_idx * CHUNK_PIXELS;
            let count = dst_chunk.len() / 4;
            let src_slice = &cmyk16[start_px * 4..(start_px + count) * 4];
            if let Some(ref xf) = xform {
                let mut rgb = vec![0u16; count * 3];
                xf.transform_cmyk16_to_rgb16(src_slice, &mut rgb);
                for (dst, rgb_px) in dst_chunk
                    .as_chunks_mut::<4>()
                    .0
                    .iter_mut()
                    .zip(rgb.as_chunks::<3>().0)
                {
                    dst[0] = rgb_px[0];
                    dst[1] = rgb_px[1];
                    dst[2] = rgb_px[2];
                    dst[3] = u16::MAX;
                }
            } else {
                // Fallback naive CMYK->RGB when no CMYK ICC profile is embedded.
                for (dst, cmyk) in dst_chunk
                    .as_chunks_mut::<4>()
                    .0
                    .iter_mut()
                    .zip(src_slice.as_chunks::<4>().0)
                {
                    let c = f32::from(cmyk[0]) / 65535.0;
                    let m = f32::from(cmyk[1]) / 65535.0;
                    let y = f32::from(cmyk[2]) / 65535.0;
                    let k = f32::from(cmyk[3]) / 65535.0;
                    dst[0] = ((1.0 - c) * (1.0 - k) * 65535.0).round() as u16;
                    dst[1] = ((1.0 - m) * (1.0 - k) * 65535.0).round() as u16;
                    dst[2] = ((1.0 - y) * (1.0 - k) * 65535.0).round() as u16;
                    dst[3] = u16::MAX;
                }
            }
        });

    RgbaBuffer16::from_raw(width, height, out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn srgb_green_maps_inside_display_p3_and_rec2020_preserving_alpha() {
        let alpha = 43_210u16;
        let src = RgbaBuffer16::new_solid(4, 4, Rgba16::new(0, 65_535, 0, alpha)).unwrap();

        let p3 = transform_rgba16_to_display(
            &src,
            &SourceProfile::ImplicitSrgb,
            DisplayColorSpace::DisplayP3,
        );
        let px_p3 = p3.get_pixel(1, 2).unwrap();
        assert_eq!(px_p3.a, alpha);
        // Pure sRGB green lies inside Display P3 (~0.458, 0.985, 0.298), so G drops slightly and R rises.
        assert!(
            (64_000..=64_900).contains(&px_p3.g),
            "unexpected P3 green: {}",
            px_p3.g
        );
        assert!(
            px_p3.r > 15_000 && px_p3.r < 35_000,
            "unexpected P3 red: {}",
            px_p3.r
        );

        let rec = transform_rgba16_to_display(
            &src,
            &SourceProfile::ImplicitSrgb,
            DisplayColorSpace::Rec2020Srgb,
        );
        let px_rec = rec.get_pixel(0, 0).unwrap();
        assert_eq!(px_rec.a, alpha);
        // In BT.2020, sRGB green needs even more red component than in Display P3.
        assert!(
            px_rec.r > px_p3.r,
            "rec2020 R {} should exceed p3 R {}",
            px_rec.r,
            px_p3.r
        );
    }

    #[test]
    fn embedded_icc_profile_roundtrips_and_transforms_accurately() {
        let p3 = IccProfile::from_cicp_rgb(CicpPrimaries::DisplayP3, CicpTransfer::Srgb).unwrap();
        let bytes = p3.to_bytes().unwrap();
        let parsed = IccProfile::from_bytes(&bytes).unwrap();
        assert_eq!(parsed.color_model(), ProfileColorModel::Rgb);

        // Pure Display P3 green -> Adobe RGB or Rec.2020 should retain wide saturation.
        let src = RgbaBuffer16::new_solid(2, 2, Rgba16::new(0, 65_535, 0, u16::MAX)).unwrap();
        let source = SourceProfile::Icc(parsed);

        let same = transform_rgba16_to_display(&src, &source, DisplayColorSpace::DisplayP3);
        let px_same = same.get_pixel(0, 0).unwrap();
        assert_eq!(px_same.g, 65_535);
        assert!(px_same.r < 100);

        let to_rec = transform_rgba16_to_display(&src, &source, DisplayColorSpace::Rec2020Srgb);
        let px_rec = to_rec.get_pixel(0, 0).unwrap();
        assert!(px_rec.g < 65_535 && px_rec.r > 5_000);
    }

    #[test]
    fn exif_orientation_and_avif_transform_match_expected_corners() {
        let mut buf = RgbaBuffer16::new_solid(3, 2, Rgba16::OPAQUE_BLACK).unwrap();
        // Mark top-left red, top-right green, bottom-left blue.
        buf.set_pixel(0, 0, Rgba16::new(65_535, 0, 0, 65_535));
        buf.set_pixel(2, 0, Rgba16::new(0, 65_535, 0, 65_535));
        buf.set_pixel(0, 1, Rgba16::new(0, 0, 65_535, 65_535));

        let r90 = buf.apply_exif_orientation(6); // 90 CW -> 2x3
        assert_eq!((r90.width, r90.height), (2, 3));
        assert_eq!(r90.get_pixel(1, 0).unwrap().r, 65_535); // top-left moved to top-right
        assert_eq!(r90.get_pixel(1, 2).unwrap().g, 65_535); // top-right moved to bottom-right
        assert_eq!(r90.get_pixel(0, 0).unwrap().b, 65_535); // bottom-left moved to top-left

        let r180 = buf.apply_avif_irot_imir(180, None);
        assert_eq!(r180.get_pixel(2, 1).unwrap().r, 65_535);
    }

    #[test]
    fn box_downsample_averages_and_preserves_aspect_ratio() {
        let mut buf = RgbaBuffer16::new_solid(400, 200, Rgba16::new(0, 0, 0, 65_535)).unwrap();
        for x in 0..400 {
            for y in 0..200 {
                if (x + y) % 2 == 0 {
                    buf.set_pixel(x, y, Rgba16::new(60_000, 20_000, 0, 65_535));
                }
            }
        }
        let thumb = buf.downsample_box_16(100);
        assert_eq!((thumb.width, thumb.height), (100, 50));
        let px = thumb.get_pixel(50, 25).unwrap();
        assert!(
            (25_000..=35_000).contains(&px.r),
            "unexpected avg r: {}",
            px.r
        );
        assert!(
            (8_000..=12_000).contains(&px.g),
            "unexpected avg g: {}",
            px.g
        );
    }

    #[test]
    fn from_rgb8_oriented_and_downsample_match_expected_corners() {
        // 3x2 RGB8 image: TL=red, TR=green, BL=blue, others=gray.
        let rgb8: Vec<u8> = vec![
            255, 0, 0, 128, 128, 128, 0, 255, 0, 0, 0, 255, 128, 128, 128, 64, 64, 64,
        ];
        let o1 = RgbaBuffer16::from_rgb8_oriented(3, 2, &rgb8, 1).unwrap();
        assert_eq!((o1.width, o1.height), (3, 2));
        assert_eq!(o1.get_pixel(0, 0).unwrap().r, 65_535);
        assert_eq!(o1.get_pixel(2, 0).unwrap().g, 65_535);
        assert_eq!(o1.get_pixel(0, 1).unwrap().b, 65_535);

        let o3 = RgbaBuffer16::from_rgb8_oriented(3, 2, &rgb8, 3).unwrap();
        assert_eq!((o3.width, o3.height), (3, 2));
        assert_eq!(o3.get_pixel(2, 1).unwrap().r, 65_535);

        let o6 = RgbaBuffer16::from_rgb8_oriented(3, 2, &rgb8, 6).unwrap();
        assert_eq!((o6.width, o6.height), (2, 3));
        assert_eq!(o6.get_pixel(1, 0).unwrap().r, 65_535);
        assert_eq!(o6.get_pixel(1, 2).unwrap().g, 65_535);
        assert_eq!(o6.get_pixel(0, 0).unwrap().b, 65_535);

        let o8 = RgbaBuffer16::from_rgb8_oriented(3, 2, &rgb8, 8).unwrap();
        assert_eq!((o8.width, o8.height), (2, 3));
        assert_eq!(o8.get_pixel(0, 2).unwrap().r, 65_535);

        // Downsample 400x200 RGB8 -> 100x50
        let mut big = vec![0u8; 400 * 200 * 3];
        for y in 0..200 {
            for x in 0..400 {
                if (x + y) % 2 == 0 {
                    let i = (y * 400 + x) * 3;
                    big[i] = 200;
                    big[i + 1] = 100;
                }
            }
        }
        let thumb = RgbaBuffer16::downsample_from_rgb8(400, 200, &big, 100).unwrap();
        assert_eq!((thumb.width, thumb.height), (100, 50));
        let px = thumb.get_pixel(50, 25).unwrap();
        assert!(
            (22_000..=29_000).contains(&px.r),
            "unexpected avg r: {}",
            px.r
        );
        assert!(
            (10_000..=15_000).contains(&px.g),
            "unexpected avg g: {}",
            px.g
        );
        assert_eq!(px.a, u16::MAX);
    }

    #[test]
    fn transform_rgba16_in_place_preserves_alpha_and_converts_p3() {
        let alpha = 12_345u16;
        let mut buf = RgbaBuffer16::new_solid(4, 4, Rgba16::new(0, 65_535, 0, alpha)).unwrap();
        transform_rgba16_in_place(
            &mut buf,
            &SourceProfile::ImplicitSrgb,
            DisplayColorSpace::DisplayP3,
        );
        let px = buf.get_pixel(2, 1).unwrap();
        assert_eq!(px.a, alpha);
        assert!(
            (64_000..=64_900).contains(&px.g),
            "unexpected P3 green: {}",
            px.g
        );
        assert!(
            px.r > 15_000 && px.r < 35_000,
            "unexpected P3 red: {}",
            px.r
        );
    }

    #[test]
    fn wayland_probe_never_panics() {
        let diag = probe_wayland_color_management();
        let _ = diag.recommended_space.name();
    }
}
