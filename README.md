<p align="center"><img src="qt-shell/resources/icons/de.colorcube.lumaview.svg" width="112" alt="LumaView icon"></p>

# LumaView — Colour-Managed Image Viewer for KDE Plasma

> **Language / Sprache:** English | [Deutsch](docs/README.de.md)

**LumaView** is a fast, read-only image viewer for **KDE Plasma on Wayland** that shows photos in their **correct colours**. It converts the embedded ICC profile (or CICP tag) in **16 bit** with LittleCMS 2. It hands the result to KWin in a wide-gamut colour space, and KWin maps that onto each monitor's own profile.

**Why?** I could not find an image viewer that shows images with colour profiles correctly under Wayland. Under X11 a viewer converts to the monitor profile itself. On Wayland the compositor owns the monitor, so the viewer has to tell it which colour space its pixels are in. LumaView does exactly that, via the Wayland colour management protocol (`wp_color_manager_v1`). An Adobe RGB or Display P3 photo then looks the same in LumaView as in your photo editor. On a wide-gamut monitor its saturated colours are not clipped to sRGB.

LumaView also opens the **modern formats** cameras and photo tools now write:
- **AVIF** and **JPEG XL**, with ICC and CICP, 10/12-bit and HDR tone mapping;
- **16-bit TIFF and PNG**;
- JPEG, WebP, BMP, GIF and QOI.

![LumaView – single image](docs/images/lumaview-single.png)
*Single image*

![LumaView – single image with filmstrip](docs/images/lumaview-filmstrip.png)
*Single image with filmstrip*

![LumaView – tile grid of a folder](docs/images/lumaview-grid.png)
*Folder as tile grid*

## Features

- **Colour management end to end:**
  - Embedded ICC v2/v4 profiles (RGB matrix/CLUT, greyscale, CMYK) are converted in **16-bit precision** with LittleCMS 2. So are CICP/NCLX tags, including HDR PQ/HLG → SDR tone mapping.
  - The image area is a Wayland surface of its own. It is tagged with a wide-gamut colour space: `Rec. 2020`, `Display P3`, `Adobe RGB` or `sRGB`, whichever the compositor offers. The window around it stays sRGB, so the Plasma interface keeps its normal colours.
  - **KWin** maps that colour space onto each monitor's ICC profile, for example a profile measured with [KelvinCal](https://github.com/colorcube/kelvincal).
  - *Help → Color Management & Wayland Status…* shows what the compositor supports and which colour space LumaView uses.
- **Modern image formats with pure-Rust decoders:**
  - AVIF: 8/10/12-bit, ICC & CICP, rotation and mirroring, alpha.
  - JPEG XL: multithreaded, ICC & CICP, alpha.
  - PNG: 8/16-bit, `iCCP`, `cICP`. TIFF: 8/16-bit.
  - JPEG, WebP, BMP, GIF and QOI.
- **Three views:**
  - single image, single image with filmstrip, and the folder as tile grid;
  - zoom at the mouse pointer, 100 % and fit, panning, full screen.
- **Fast start:** an image opened on its own is decoded at once. LumaView reads the folder around it only when you browse or switch to filmstrip or tile grid. Thumbnails are cached on disk.
- **Drag and drop:** drop an image onto the window to show it; its folder fills the filmstrip and the tile grid. Drop a folder to see it as tile grid.
- **Strictly read-only, no camera RAW:** LumaView never edits, saves or deletes. It leaves RAW files out, including DNG/CFA files disguised as `.tif`.
- **Native KDE Plasma 6 application:**
  - English and German;
  - KDE colour schemes, including the Luma schemes *Luma Pro* and *Luma Studio* shared with LumaPrint and LumaZine;
  - adjustable canvas background;
  - configurable shortcuts.
- **`lumaview-cli`:** command-line tools for image information, folder scan and decode benchmark. It also renders a colour-managed PNG preview and prints the Wayland colour diagnostics.

## The Luma family

LumaView is part of a small family of colour-managed photo tools for Linux and KDE Plasma:

| | |
| :--- | :--- |
| [**LumaPrint**](https://github.com/colorcube/lumaprint) | Fine-art print layout with soft proof and 16-bit ICC colour management through CUPS |
| [**LumaZine**](https://github.com/colorcube/lumazine) | Photo zines and saddle-stitched booklets, built on LumaPrint |
| **LumaView** | Colour-managed image viewer for Wayland |
| [**KelvinCal**](https://github.com/colorcube/kelvincal) | Display calibration for KDE Plasma on Wayland. It sets the monitor over DDC/CI, measures an ICC profile with ArgyllCMS and activates it in KWin |

KelvinCal gives your monitor the right profile and LumaView shows your photos with it. LumaPrint and LumaZine print them.

## Views & controls

| Key | Action |
| :--- | :--- |
| `1` / `2` / `3` | Single image / single image with filmstrip / folder as tile grid |
| Mouse wheel, `+` / `-` | Zoom at the pointer |
| `0` or `F` / `Ctrl+0` | Fit to window / 100 % (double-click toggles both) |
| Left or middle mouse drag | Pan |
| `←` / `→`, `Space`, `PgUp` / `PgDown` | Previous / next image |
| `F11` | Full screen |
| `Ctrl+O`, `Ctrl+Shift+O` | Open image, open folder |
| `Ctrl+I` | Image information |

## Installation

**Packages:** each [release](https://github.com/colorcube/lumaview/releases) has one `.rpm` and one `.deb`, for x86_64 and aarch64. They are built on Debian 13. They are tested on Debian 13, Ubuntu 26.04, Fedora 44 and 45, and openSUSE Tumbleweed.

```bash
sudo dnf install ./lumaview-*.x86_64.rpm          # Fedora
sudo zypper install ./lumaview-*.x86_64.rpm       # openSUSE
sudo apt install ./lumaview_*_amd64.deb           # Debian, Ubuntu
```

**Requirements:** KDE Plasma 6 on Wayland. For colour management KWin needs the Wayland colour management protocol. Without it, for example under X11, LumaView shows images in sRGB.

**From source:** you need:
- Rust (see `rust-version` in `Cargo.toml`), CMake and a C++20 compiler;
- Qt 6.6+;
- the KDE Frameworks 6 development packages: XmlGui, ConfigWidgets, ColorScheme, CoreAddons, I18n, WidgetsAddons;
- LittleCMS 2 and the Wayland client headers.

```bash
./scripts/install-local.sh      # builds and installs into ~/.local
./scripts/uninstall-local.sh
```

Plasma may still show an old icon after installing; see [the KDE icon cache](#the-kde-icon-cache).

## Development

```bash
cargo fmt --all
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
cmake -B build -DCMAKE_BUILD_TYPE=Release && cmake --build build -j
```

- **Rust crates:**
  - `crates/cms`: LittleCMS 2 transforms.
  - `crates/codecs`: decoders, profile and RAW detection.
  - `crates/catalog`: folder scan, thumbnails, background decoding.
  - `crates/session`: view state.
  - `crates/ffi`: C ABI for the Qt shell.
  - `apps/lumaview-cli`: the command-line tools.
- **Qt shell:** `qt-shell/` is the KDE Plasma / Qt 6 interface: a `KXmlGuiWindow`, with a `QOpenGLWindow` for the image area.
- **Packages:**
  - `scripts/build-packages-container.sh` builds the `.rpm` and `.deb` in a Debian 13 container, as the release workflow does.
  - `scripts/test-packages.sh` installs them on each supported distribution.
- **Screenshots:** `LUMAVIEW_SNAPSHOT=<dir> LUMAVIEW_SNAPSHOT_VIEW=single|filmstrip|grid lumaview <image>` saves `window.png` and quits. Use a separate `XDG_CONFIG_HOME`, since the settings are saved as usual.
- **Colour schemes:** the `.colors` files in `qt-shell/resources/color-schemes` are copies of LumaPrint's generated Luma colour schemes.

### The KDE icon cache

Plasma keeps rendered icons in `~/.cache/icon-cache.kcache`. To make it pick up a changed application icon:

```bash
rm ~/.cache/icon-cache.kcache
kbuildsycoca6 --noincremental
systemctl --user restart plasma-plasmashell
```

## License

GPL-3.0-or-later
