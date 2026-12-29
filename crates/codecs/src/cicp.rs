//! CICP/NCLX color-space resolution and HDR (PQ / HLG) to SDR tone mapping for 16-bit buffers.

use lumaview_cms::{CicpPrimaries, CicpTransfer, IccProfile, RgbaBuffer16, SourceProfile};
use rayon::prelude::*;

/// CICP transfer codes defined by ITU-T H.273.
pub const CICP_TRANSFER_PQ: u8 = 16;
pub const CICP_TRANSFER_HLG: u8 = 18;

/// Resolves a CICP `(primaries, transfer)` pair into a `SourceProfile`.
/// For HDR PQ/HLG inputs, converts pixels in-place from PQ/HLG to linear light, applies
/// smooth SDR roll-off tone mapping (203 nits diffuse white per ITU-R BT.2408), and encodes
/// back to sRGB transfer curve so the downstream `liblcms2` pass retains wide-gamut primaries.
pub fn resolve_cicp_and_tonemap(
    primaries_code: u8,
    transfer_code: u8,
    rgba: &mut RgbaBuffer16,
) -> SourceProfile {
    let primaries = CicpPrimaries::from_code(primaries_code).unwrap_or(CicpPrimaries::Bt709);

    if transfer_code == CICP_TRANSFER_PQ {
        tonemap_hdr_in_place(rgba, false);
        if let Some(profile) = IccProfile::from_cicp_rgb(primaries, CicpTransfer::Srgb) {
            return SourceProfile::Cicp {
                primaries,
                transfer: CicpTransfer::Srgb,
                profile,
                hdr_tone_mapped: true,
            };
        }
    } else if transfer_code == CICP_TRANSFER_HLG {
        tonemap_hdr_in_place(rgba, true);
        if let Some(profile) = IccProfile::from_cicp_rgb(primaries, CicpTransfer::Srgb) {
            return SourceProfile::Cicp {
                primaries,
                transfer: CicpTransfer::Srgb,
                profile,
                hdr_tone_mapped: true,
            };
        }
    }

    let transfer = CicpTransfer::from_sdr_code(transfer_code).unwrap_or(CicpTransfer::Srgb);
    if primaries == CicpPrimaries::Bt709 && transfer == CicpTransfer::Srgb {
        return SourceProfile::ImplicitSrgb;
    }
    match IccProfile::from_cicp_rgb(primaries, transfer) {
        Some(profile) => SourceProfile::Cicp {
            primaries,
            transfer,
            profile,
            hdr_tone_mapped: false,
        },
        None => SourceProfile::ImplicitSrgb,
    }
}

/// Inverse SMPTE ST 2084 (PQ) EOTF mapping normalized `[0, 1]` -> linear luminance in `[0, 1]`
/// scaled so reference diffuse white (203 nits) maps to `1.0`.
#[inline]
fn pq_to_ref_linear(v: f32) -> f32 {
    const M1: f32 = 2610.0 / 16384.0;
    const M2: f32 = 2523.0 / 32.0;
    const C1: f32 = 3424.0 / 4096.0;
    const C2: f32 = 2413.0 / 128.0;
    const C3: f32 = 2392.0 / 128.0;
    const REF_WHITE_SCALE: f32 = 10_000.0 / 203.0;

    let vp = v.clamp(0.0, 1.0).powf(1.0 / M2);
    let num = (vp - C1).max(0.0);
    let den = (C2 - C3 * vp).max(1e-6);
    (num / den).powf(1.0 / M1) * REF_WHITE_SCALE
}

/// Inverse ARIB STD-B67 (HLG) OETF mapping normalized `[0, 1]` -> scene linear scaled so
/// reference white (`0.75`) maps close to `1.0`.
#[inline]
fn hlg_to_ref_linear(v: f32) -> f32 {
    const A: f32 = 0.178_832_77;
    const B: f32 = 0.284_668_92;
    const C: f32 = 0.559_910_7;
    let e = v.clamp(0.0, 1.0);
    let scene = if e <= 0.5 {
        (e * e) / 3.0
    } else {
        (((e - C) / A).exp() + B) / 12.0
    };
    scene * 3.8
}

/// Smooth soft-shoulder compression mapping `[0, +inf)` to `[0, 1]` while keeping
/// mid-tones and reference diffuse white natural.
#[inline]
fn tone_map_reinhard_extended(l: f32) -> f32 {
    const L_WHITE: f32 = 4.0; // ~800 nits peak roll-off relative to 203 nits white
    let x = l.max(0.0);
    let num = x * (1.0 + x / (L_WHITE * L_WHITE));
    (num / (1.0 + x)).clamp(0.0, 1.0)
}

#[inline]
fn linear_to_srgb(c: f32) -> f32 {
    let c = c.clamp(0.0, 1.0);
    if c <= 0.003_130_8 {
        c * 12.92
    } else {
        1.055 * c.powf(1.0 / 2.4) - 0.055
    }
}

fn tonemap_hdr_in_place(rgba: &mut RgbaBuffer16, is_hlg: bool) {
    rgba.data.par_chunks_exact_mut(4).for_each(|px| {
        let eotf = |u: u16| {
            let v = f32::from(u) / 65535.0;
            if is_hlg {
                hlg_to_ref_linear(v)
            } else {
                pq_to_ref_linear(v)
            }
        };
        let r = tone_map_reinhard_extended(eotf(px[0]));
        let g = tone_map_reinhard_extended(eotf(px[1]));
        let b = tone_map_reinhard_extended(eotf(px[2]));
        px[0] = (linear_to_srgb(r) * 65535.0).round() as u16;
        px[1] = (linear_to_srgb(g) * 65535.0).round() as u16;
        px[2] = (linear_to_srgb(b) * 65535.0).round() as u16;
    });
}
