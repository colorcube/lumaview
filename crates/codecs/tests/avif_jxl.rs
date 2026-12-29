use lumaview_cms::DisplayColorSpace;
use lumaview_codecs::{ImageFormatKind, load_image_file};
use std::path::PathBuf;

fn fixture_path(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join("fixtures")
        .join(name)
}

#[test]
fn decodes_real_avif_fixture_with_zenavif_and_transforms_to_display_p3() {
    let path = fixture_path("sample.avif");
    let img = load_image_file(&path).expect("AVIF fixture must decode via zenavif");
    assert_eq!(img.format, ImageFormatKind::Avif);
    assert_eq!((img.width(), img.height()), (16, 16));
    let p3 = img.to_display_rgba16(DisplayColorSpace::DisplayP3);
    assert_eq!((p3.width, p3.height), (16, 16));
    let top = p3.get_pixel(8, 0).expect("top pixel");
    let bottom = p3.get_pixel(8, 15).expect("bottom pixel");
    assert!(
        top.r > bottom.r,
        "gradient should transition from red to lime: top={top:?} bottom={bottom:?}"
    );
    assert!(
        bottom.g > top.g,
        "gradient should transition from red to lime: top={top:?} bottom={bottom:?}"
    );
}

#[test]
fn decodes_real_jxl_fixture_with_jxl_oxide_and_transforms_to_display_p3() {
    let path = fixture_path("sample.jxl");
    let img = load_image_file(&path).expect("JXL fixture must decode via jxl-oxide");
    assert_eq!(img.format, ImageFormatKind::Jxl);
    assert_eq!((img.width(), img.height()), (16, 16));
    let p3 = img.to_display_rgba16(DisplayColorSpace::DisplayP3);
    assert_eq!((p3.width, p3.height), (16, 16));
    let top = p3.get_pixel(8, 0).expect("top pixel");
    let bottom = p3.get_pixel(8, 15).expect("bottom pixel");
    assert!(
        top.b > bottom.b,
        "gradient should transition from blue to yellow: top={top:?} bottom={bottom:?}"
    );
    assert!(
        bottom.r > top.r,
        "gradient should transition from blue to yellow: top={top:?} bottom={bottom:?}"
    );
}
