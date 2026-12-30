# Changelog

## 0.1.0 – 2026-12-30

First public release.

- Colour-managed image viewer for KDE Plasma on Wayland:
  - Embedded ICC v2/v4 profiles and CICP tags (with HDR PQ/HLG → SDR tone mapping) are converted in 16 bit with LittleCMS 2.
  - The image area is shown in a wide-gamut colour space via `wp_color_manager_v1`, and KWin maps it onto each monitor's profile.
- AVIF, JPEG XL, 16-bit TIFF and PNG, JPEG, WebP, BMP, GIF and QOI; camera RAW files are left out.
- Single image, single image with filmstrip, folder as tile grid; thumbnails cached on disk.
- Drag and drop of images and folders, also onto the image area.
- KDE colour schemes including the Luma schemes *Luma Pro* and *Luma Studio*. The menu bar follows a scheme change at once.
- English and German.
- `lumaview-cli` for image information, folder scan, benchmark, colour-managed PNG preview and Wayland diagnostics.
- Packages (`.rpm`, `.deb`, x86_64 and aarch64) for Debian 13, Ubuntu 26.04, Fedora 44/45 and openSUSE Tumbleweed (x86_64 only: openSUSE's Qt for ARM is built for OpenGL ES).
