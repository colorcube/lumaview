//! Supported non-RAW image format whitelist and strict two-stage camera RAW exclusion.

use std::path::Path;

/// Supported image formats (strictly excluding camera RAW formats).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ImageFormatKind {
    Jpeg,
    Png,
    Tiff,
    Webp,
    Avif,
    Jxl,
    Bmp,
    Gif,
    Qoi,
}

impl ImageFormatKind {
    pub const fn name(self) -> &'static str {
        match self {
            Self::Jpeg => "JPEG",
            Self::Png => "PNG",
            Self::Tiff => "TIFF",
            Self::Webp => "WebP",
            Self::Avif => "AVIF",
            Self::Jxl => "JPEG XL",
            Self::Bmp => "BMP",
            Self::Gif => "GIF",
            Self::Qoi => "QOI",
        }
    }

    pub fn from_extension(ext: &str) -> Option<Self> {
        match ext.to_ascii_lowercase().as_str() {
            "jpg" | "jpeg" | "jpe" | "jfif" => Some(Self::Jpeg),
            "png" => Some(Self::Png),
            "tif" | "tiff" => Some(Self::Tiff),
            "webp" => Some(Self::Webp),
            "avif" => Some(Self::Avif),
            "jxl" => Some(Self::Jxl),
            "bmp" | "dib" => Some(Self::Bmp),
            "gif" => Some(Self::Gif),
            "qoi" => Some(Self::Qoi),
            _ => None,
        }
    }
}

/// Returns `true` if `ext` (without leading dot) is a known camera RAW file extension.
pub fn is_raw_extension(ext: &str) -> bool {
    matches!(
        ext.to_ascii_lowercase().as_str(),
        "cr2"
            | "cr3"
            | "crw"
            | "nef"
            | "nrw"
            | "arw"
            | "srf"
            | "sr2"
            | "dng"
            | "raf"
            | "orf"
            | "ori"
            | "rw2"
            | "rwl"
            | "raw"
            | "pef"
            | "ptx"
            | "srw"
            | "3fr"
            | "fff"
            | "iiq"
            | "erf"
            | "kdc"
            | "k25"
            | "dcr"
            | "dcs"
            | "drf"
            | "mef"
            | "mos"
            | "mrw"
            | "x3f"
            | "bay"
            | "cap"
            | "eip"
            | "gpr"
            | "mdc"
            | "pxn"
            | "r3d"
            | "rwz"
    )
}

/// Fast path-extension check used by the on-demand directory scanner.
/// Accepts only whitelisted non-RAW image formats without opening the file.
pub fn is_supported_candidate_path(path: &Path) -> bool {
    let Some(ext) = path.extension().and_then(|e| e.to_str()) else {
        return false;
    };
    if is_raw_extension(ext) {
        return false;
    }
    ImageFormatKind::from_extension(ext).is_some()
}

/// Detects format from container/header magic bytes after confirming it is not a RAW image.
pub fn sniff_format(bytes: &[u8]) -> Option<ImageFormatKind> {
    if bytes.starts_with(&[0xFF, 0xD8, 0xFF]) {
        return Some(ImageFormatKind::Jpeg);
    }
    if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        return Some(ImageFormatKind::Png);
    }
    if bytes.starts_with(b"II*\0") || bytes.starts_with(b"MM\0*") {
        return Some(ImageFormatKind::Tiff);
    }
    if bytes.len() >= 12 && bytes.get(0..4) == Some(b"RIFF") && bytes.get(8..12) == Some(b"WEBP") {
        return Some(ImageFormatKind::Webp);
    }
    if bytes.starts_with(&[0xFF, 0x0A])
        || bytes.starts_with(&[
            0x00, 0x00, 0x00, 0x0C, b'J', b'X', b'L', b' ', 0x0D, 0x0A, 0x87, 0x0A,
        ])
    {
        return Some(ImageFormatKind::Jxl);
    }
    if is_avif_container(bytes) {
        return Some(ImageFormatKind::Avif);
    }
    if bytes.starts_with(b"qoif") {
        return Some(ImageFormatKind::Qoi);
    }
    if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") {
        return Some(ImageFormatKind::Gif);
    }
    if bytes.starts_with(b"BM") {
        return Some(ImageFormatKind::Bmp);
    }
    None
}

fn is_avif_container(bytes: &[u8]) -> bool {
    if bytes.len() < 16 || bytes.get(4..8) != Some(b"ftyp") {
        return false;
    }
    let box_len = u32::from_be_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]) as usize;
    let end = box_len.clamp(16, bytes.len().min(64));
    let major = bytes.get(8..12);
    if matches!(major, Some(b"avif") | Some(b"avis")) {
        return true;
    }
    // Check compatible brands (4-byte entries starting at offset 16).
    let mut off = 16usize;
    while off + 4 <= end {
        if matches!(bytes.get(off..off + 4), Some(b"avif") | Some(b"avis")) {
            return true;
        }
        off += 4;
    }
    false
}

/// Second-stage content inspection that rejects camera RAW files even when renamed (e.g. `.tif`).
pub fn is_raw_content(bytes: &[u8]) -> bool {
    // Fujifilm RAF
    if bytes.starts_with(b"FUJIFILMCCD-RAW") {
        return true;
    }
    // Olympus ORF
    if bytes.starts_with(b"IIRO") || bytes.starts_with(b"IIRS") {
        return true;
    }
    // Panasonic RW2
    if bytes.starts_with(b"IIU\0") {
        return true;
    }
    // Sigma X3F
    if bytes.starts_with(b"FOVb") {
        return true;
    }
    // Minolta MRW
    if bytes.starts_with(b"\0MRM") {
        return true;
    }
    // Canon CR2 (TIFF header + "CR" marker at offset 8)
    if bytes.starts_with(b"II*\0") && bytes.get(8..10) == Some(b"CR") {
        return true;
    }
    // Canon CR3 (ISOBMFF brand "crx ")
    if bytes.len() >= 12 && bytes.get(4..8) == Some(b"ftyp") && bytes.get(8..12) == Some(b"crx ") {
        return true;
    }
    // TIFF-based RAWs (DNG, NEF, ARW, PEF, SRW, etc.) disguised as .tif/.tiff
    if bytes.starts_with(b"II*\0") || bytes.starts_with(b"MM\0*") {
        return is_tiff_raw_ifd(bytes);
    }
    false
}

fn is_tiff_raw_ifd(bytes: &[u8]) -> bool {
    let little = bytes.starts_with(b"II");
    let read_u16 = |o: usize| -> Option<u16> {
        let s: [u8; 2] = bytes.get(o..o + 2)?.try_into().ok()?;
        Some(if little {
            u16::from_le_bytes(s)
        } else {
            u16::from_be_bytes(s)
        })
    };
    let read_u32 = |o: usize| -> Option<u32> {
        let s: [u8; 4] = bytes.get(o..o + 4)?.try_into().ok()?;
        Some(if little {
            u32::from_le_bytes(s)
        } else {
            u32::from_be_bytes(s)
        })
    };

    let Some(ifd_off_u32) = read_u32(4) else {
        return false;
    };
    let Ok(ifd_off) = usize::try_from(ifd_off_u32) else {
        return false;
    };
    let Some(entry_count) = read_u16(ifd_off) else {
        return false;
    };
    let count = usize::from(entry_count).min(512);
    for i in 0..count {
        let Some(entry) = ifd_off.checked_add(2).and_then(|b| b.checked_add(i * 12)) else {
            break;
        };
        let Some(tag) = read_u16(entry) else {
            break;
        };
        match tag {
            // DNGVersion (0xC612) or DNGBackwardVersion (0xC613)
            0xC612 | 0xC613 => return true,
            // CFARepeatPatternDim / CFAPattern / SonyToneCurve / NikonNEFMarker
            33421 | 33422 => return true,
            // PhotometricInterpretation == 32803 (CFA) or 34892 (LinearRaw)
            262 => {
                if let Some(val) = read_u16(entry + 8)
                    && matches!(val, 32803 | 34892)
                {
                    return true;
                }
            }
            _ => {}
        }
    }
    false
}
