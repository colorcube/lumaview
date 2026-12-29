//! Isolated unsafe FFI bindings to LittleCMS 2 (`liblcms2`).

use std::ffi::{c_char, c_int, c_uint, c_void};
use std::ptr;

pub type CmsContext = *mut c_void;
pub type CmsHProfile = *mut c_void;
pub type CmsHTransform = *mut c_void;
pub type CmsToneCurve = c_void;

/// `TYPE_GRAY_16`: `COLORSPACE_SH(PT_GRAY=3) | CHANNELS_SH(1) | BYTES_SH(2)`.
pub const TYPE_GRAY_16: u32 = (3 << 16) | (1 << 3) | 2;
/// `TYPE_RGB_16`: `COLORSPACE_SH(PT_RGB=4) | CHANNELS_SH(3) | BYTES_SH(2)`.
pub const TYPE_RGB_16: u32 = (4 << 16) | (3 << 3) | 2;
/// `TYPE_RGBA_16`: `COLORSPACE_SH(PT_RGB=4) | EXTRA_SH(1) | CHANNELS_SH(3) | BYTES_SH(2)`.
pub const TYPE_RGBA_16: u32 = (4 << 16) | (1 << 7) | (3 << 3) | 2;
/// `TYPE_CMYK_16`: `COLORSPACE_SH(PT_CMYK=6) | CHANNELS_SH(4) | BYTES_SH(2)`.
pub const TYPE_CMYK_16: u32 = (6 << 16) | (4 << 3) | 2;

pub const INTENT_PERCEPTUAL: u32 = 0;
pub const INTENT_RELATIVE_COLORIMETRIC: u32 = 1;

pub const CMS_FLAGS_NOCACHE: u32 = 0x0040;
pub const CMS_FLAGS_BLACKPOINTCOMPENSATION: u32 = 0x2000;
pub const CMS_FLAGS_COPY_ALPHA: u32 = 0x0400_0000;

pub const CMS_INFO_DESCRIPTION: u32 = 0;

pub const CMS_SIG_GRAY_DATA: u32 = 0x4752_4159; // 'GRAY'
pub const CMS_SIG_RGB_DATA: u32 = 0x5247_4220; // 'RGB '
pub const CMS_SIG_CMYK_DATA: u32 = 0x434D_594B; // 'CMYK'

pub const CMS_SIG_A2B0_TAG: u32 = 0x4132_4230; // 'A2B0'
pub const CMS_SIG_RED_MATRIX_COLUMN_TAG: u32 = 0x7258_595A; // 'rXYZ'
pub const CMS_SIG_GREEN_MATRIX_COLUMN_TAG: u32 = 0x6758_595A; // 'gXYZ'
pub const CMS_SIG_BLUE_MATRIX_COLUMN_TAG: u32 = 0x6258_595A; // 'bXYZ'

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct CmsCIExyY {
    pub x: f64,
    pub y: f64,
    pub big_y: f64,
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct CmsCIExyYTriple {
    pub red: CmsCIExyY,
    pub green: CmsCIExyY,
    pub blue: CmsCIExyY,
}

#[link(name = "lcms2")]
unsafe extern "C" {
    fn cmsOpenProfileFromMemTHR(
        context_id: CmsContext,
        mem_ptr: *const c_void,
        dw_size: u32,
    ) -> CmsHProfile;
    fn cmsCloseProfile(h_profile: CmsHProfile) -> c_int;
    fn cmsCreate_sRGBProfileTHR(context_id: CmsContext) -> CmsHProfile;
    fn cmsCreateRGBProfileTHR(
        context_id: CmsContext,
        white_point: *const CmsCIExyY,
        primaries: *const CmsCIExyYTriple,
        transfer_function: *const *mut CmsToneCurve,
    ) -> CmsHProfile;
    fn cmsBuildParametricToneCurve(
        context_id: CmsContext,
        curve_type: i32,
        params: *const f64,
    ) -> *mut CmsToneCurve;
    fn cmsFreeToneCurve(curve: *mut CmsToneCurve);
    fn cmsGetColorSpace(h_profile: CmsHProfile) -> u32;
    fn cmsIsTag(h_profile: CmsHProfile, sig: u32) -> c_int;
    fn cmsGetProfileInfoASCII(
        h_profile: CmsHProfile,
        info: c_uint,
        language_code: *const c_char,
        country_code: *const c_char,
        buffer: *mut c_char,
        buffer_size: u32,
    ) -> u32;
    fn cmsCreateTransformTHR(
        context_id: CmsContext,
        input: CmsHProfile,
        input_format: u32,
        output: CmsHProfile,
        output_format: u32,
        intent: u32,
        dw_flags: u32,
    ) -> CmsHTransform;
    fn cmsDeleteTransform(h_transform: CmsHTransform);
    fn cmsDoTransform(
        transform: CmsHTransform,
        input_buffer: *const c_void,
        output_buffer: *mut c_void,
        size: u32,
    );
    fn cmsSaveProfileToMem(
        h_profile: CmsHProfile,
        mem_ptr: *mut c_void,
        bytes_needed: *mut u32,
    ) -> c_int;
}

/// Safe RAII wrapper around `cmsHPROFILE`.
pub struct ProfileHandle(CmsHProfile);

// SAFETY: `cmsHPROFILE` is immutable after creation and used exclusively via `THR`
// transform constructors with `CMS_FLAGS_NOCACHE`.
unsafe impl Send for ProfileHandle {}
unsafe impl Sync for ProfileHandle {}

impl ProfileHandle {
    pub fn from_bytes(bytes: &[u8]) -> Option<Self> {
        let len = u32::try_from(bytes.len()).ok()?;
        let handle =
            unsafe { cmsOpenProfileFromMemTHR(ptr::null_mut(), bytes.as_ptr().cast(), len) };
        if handle.is_null() {
            None
        } else {
            Some(Self(handle))
        }
    }

    pub fn create_srgb() -> Option<Self> {
        let handle = unsafe { cmsCreate_sRGBProfileTHR(ptr::null_mut()) };
        if handle.is_null() {
            None
        } else {
            Some(Self(handle))
        }
    }

    pub fn create_parametric_rgb(
        white_point: CmsCIExyY,
        primaries: CmsCIExyYTriple,
        curve_type: i32,
        curve_params: &[f64],
    ) -> Option<Self> {
        unsafe {
            let curve =
                cmsBuildParametricToneCurve(ptr::null_mut(), curve_type, curve_params.as_ptr());
            if curve.is_null() {
                return None;
            }
            let curves: [*mut CmsToneCurve; 3] = [curve, curve, curve];
            let handle = cmsCreateRGBProfileTHR(
                ptr::null_mut(),
                &raw const white_point,
                &raw const primaries,
                curves.as_ptr(),
            );
            cmsFreeToneCurve(curve);
            if handle.is_null() {
                None
            } else {
                Some(Self(handle))
            }
        }
    }

    pub fn color_space_signature(&self) -> u32 {
        unsafe { cmsGetColorSpace(self.0) }
    }

    pub fn has_tag(&self, sig: u32) -> bool {
        unsafe { cmsIsTag(self.0, sig) != 0 }
    }

    pub fn is_matrix_shaper(&self) -> bool {
        !self.has_tag(CMS_SIG_A2B0_TAG)
            && self.has_tag(CMS_SIG_RED_MATRIX_COLUMN_TAG)
            && self.has_tag(CMS_SIG_GREEN_MATRIX_COLUMN_TAG)
            && self.has_tag(CMS_SIG_BLUE_MATRIX_COLUMN_TAG)
    }

    pub fn description(&self) -> Option<String> {
        unsafe {
            let lang = b"en\0";
            let country = b"US\0";
            let needed = cmsGetProfileInfoASCII(
                self.0,
                CMS_INFO_DESCRIPTION,
                lang.as_ptr().cast(),
                country.as_ptr().cast(),
                ptr::null_mut(),
                0,
            );
            if needed == 0 || needed > 4096 {
                return None;
            }
            let mut buf = vec![0u8; needed as usize];
            let written = cmsGetProfileInfoASCII(
                self.0,
                CMS_INFO_DESCRIPTION,
                lang.as_ptr().cast(),
                country.as_ptr().cast(),
                buf.as_mut_ptr().cast(),
                needed,
            );
            if written == 0 {
                return None;
            }
            let trimmed: Vec<u8> = buf.into_iter().take_while(|&b| b != 0).collect();
            let s = String::from_utf8_lossy(&trimmed).trim().to_string();
            if s.is_empty() { None } else { Some(s) }
        }
    }

    #[cfg_attr(not(test), allow(dead_code))]
    pub fn to_bytes(&self) -> Option<Vec<u8>> {
        unsafe {
            let mut needed: u32 = 0;
            if cmsSaveProfileToMem(self.0, ptr::null_mut(), &raw mut needed) == 0 || needed == 0 {
                return None;
            }
            let mut buf = vec![0u8; needed as usize];
            if cmsSaveProfileToMem(self.0, buf.as_mut_ptr().cast(), &raw mut needed) == 0 {
                return None;
            }
            buf.truncate(needed as usize);
            Some(buf)
        }
    }
}

impl Drop for ProfileHandle {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe {
                cmsCloseProfile(self.0);
            }
        }
    }
}

/// Safe RAII wrapper around `cmsHTRANSFORM`.
pub struct TransformHandle(CmsHTransform);

// SAFETY: Always constructed with `CMS_FLAGS_NOCACHE`, making `cmsDoTransform` stateless
// and safe to call concurrently from `rayon` worker threads.
unsafe impl Send for TransformHandle {}
unsafe impl Sync for TransformHandle {}

impl TransformHandle {
    pub fn new(
        input: &ProfileHandle,
        input_format: u32,
        output: &ProfileHandle,
        output_format: u32,
        intent: u32,
        copy_alpha: bool,
    ) -> Option<Self> {
        let mut flags = CMS_FLAGS_NOCACHE | CMS_FLAGS_BLACKPOINTCOMPENSATION;
        if copy_alpha {
            flags |= CMS_FLAGS_COPY_ALPHA;
        }
        let handle = unsafe {
            cmsCreateTransformTHR(
                ptr::null_mut(),
                input.0,
                input_format,
                output.0,
                output_format,
                intent,
                flags,
            )
        };
        if handle.is_null() {
            None
        } else {
            Some(Self(handle))
        }
    }

    #[inline]
    pub fn transform_rgba16_in_place(&self, rgba_u16: &mut [u16]) {
        let count = rgba_u16.len() / 4;
        if count == 0 {
            return;
        }
        let Ok(count_u32) = u32::try_from(count) else {
            return;
        };
        let ptr = rgba_u16.as_mut_ptr();
        unsafe {
            cmsDoTransform(self.0, ptr.cast(), ptr.cast(), count_u32);
        }
    }

    #[inline]
    pub fn transform_pixel_rgba16(&self, px: [u16; 4]) -> [u16; 4] {
        let mut out = [0u16; 4];
        unsafe {
            cmsDoTransform(self.0, px.as_ptr().cast(), out.as_mut_ptr().cast(), 1);
        }
        out
    }

    #[inline]
    pub fn transform_gray16_to_rgb16(&self, gray_u16: &[u16], rgb_out: &mut [u16]) {
        let count = gray_u16.len().min(rgb_out.len() / 3);
        if count == 0 {
            return;
        }
        let Ok(count_u32) = u32::try_from(count) else {
            return;
        };
        unsafe {
            cmsDoTransform(
                self.0,
                gray_u16.as_ptr().cast(),
                rgb_out.as_mut_ptr().cast(),
                count_u32,
            );
        }
    }

    #[inline]
    pub fn transform_cmyk16_to_rgb16(&self, cmyk_u16: &[u16], rgb_out: &mut [u16]) {
        let count = (cmyk_u16.len() / 4).min(rgb_out.len() / 3);
        if count == 0 {
            return;
        }
        let Ok(count_u32) = u32::try_from(count) else {
            return;
        };
        unsafe {
            cmsDoTransform(
                self.0,
                cmyk_u16.as_ptr().cast(),
                rgb_out.as_mut_ptr().cast(),
                count_u32,
            );
        }
    }
}

impl Drop for TransformHandle {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe {
                cmsDeleteTransform(self.0);
            }
        }
    }
}
