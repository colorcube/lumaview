#!/usr/bin/env bash
# Builds one .deb and one .rpm of LumaView into dist/ (as kniff does).
#
# Build on the oldest supported system (Debian 13: glibc 2.41, Qt 6.8, KDE Frameworks 6.13; see
# scripts/build-packages-container.sh): the packages then run on newer Debian and Ubuntu, Fedora
# and openSUSE as well. Dependencies are worked out from the binaries: the .rpm names the linked
# libraries by soname, so one file fits every RPM distribution; the .deb gets the Debian package
# names from dpkg-shlibdeps. Packages are made with nfpm, which is downloaded if missing.
#
#   LUMAVIEW_MAINTAINER   "Name <address>" for the package metadata (default: colorcube)
#   BUILD_DIR, DIST_DIR   where to build and where the packages go
set -euo pipefail
PROJECT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
BUILD_DIR="${BUILD_DIR:-${PROJECT_DIR}/build-pkg}"
DIST_DIR="${DIST_DIR:-${PROJECT_DIR}/dist}"
MAINTAINER="${LUMAVIEW_MAINTAINER:-colorcube}"
NFPM_VERSION=2.48.0
declare -A NFPM_SHA256=(
    [x86_64]=6d7f9a28b2f397934403950fcbba83f598b08d02edbe79a0815b3b4897341750
    [arm64]=a9a75213763783b7669719e505474c748c5ad7dc66591a195619deb50f85c2f4
)
export PATH="${HOME}/.cargo/bin:${PATH}"

VERSION="$(sed -n 's/^project(lumaview VERSION \([0-9.]*\).*/\1/p' "${PROJECT_DIR}/CMakeLists.txt")"
case "$(uname -m)" in
    x86_64) ARCH=amd64 NFPM_ARCH=x86_64 ;;
    aarch64) ARCH=arm64 NFPM_ARCH=arm64 ;;
    *) echo "unsupported architecture $(uname -m)" >&2; exit 1 ;;
esac

nfpm_bin() {
    if command -v nfpm >/dev/null; then
        command -v nfpm
        return
    fi
    local dir="${BUILD_DIR}/nfpm-${NFPM_VERSION}"
    if [[ ! -x "${dir}/nfpm" ]]; then
        local tgz="nfpm_${NFPM_VERSION}_Linux_${NFPM_ARCH}.tar.gz"
        mkdir -p "${dir}"
        curl -fsSL -o "${dir}/${tgz}" "https://github.com/goreleaser/nfpm/releases/download/v${NFPM_VERSION}/${tgz}"
        echo "${NFPM_SHA256[$NFPM_ARCH]}  ${dir}/${tgz}" | sha256sum -c - >&2
        tar -xzf "${dir}/${tgz}" -C "${dir}" nfpm
    fi
    echo "${dir}/nfpm"
}
NFPM="$(nfpm_bin)"

# --- build -------------------------------------------------------------------------------
generator=()
command -v ninja >/dev/null && generator=(-G Ninja)
cmake -S "${PROJECT_DIR}" -B "${BUILD_DIR}" "${generator[@]}" -DCMAKE_BUILD_TYPE=Release -DCMAKE_INSTALL_PREFIX=/usr
cmake --build "${BUILD_DIR}" -j "$(nproc)"
stage="${BUILD_DIR}/stage"
rm -rf "${stage}"
DESTDIR="${stage}" cmake --install "${BUILD_DIR}" --strip >/dev/null

# --- dependencies --------------------------------------------------------------------------
binaries=("${stage}"/usr/bin/*)
# RPM: every library a binary links directly, by soname (rpm's own notation).
mapfile -t RPM_DEPENDS < <(for b in "${binaries[@]}"; do readelf -d "${b}" | sed -n 's/.*Shared library: \[\(.*\)\]/\1/p'; done |
    sort -u | grep -v '^ld-linux' | sed 's/$/()(64bit)/')
# DEB: dpkg-shlibdeps, which wants a debian/control next to it.
shlib="${BUILD_DIR}/shlibdeps"
rm -rf "${shlib}" && mkdir -p "${shlib}/debian"
printf 'Source: lumaview\n\nPackage: lumaview\nArchitecture: any\n' >"${shlib}/debian/control"
deb_line="$(cd "${shlib}" && dpkg-shlibdeps -O "${binaries[@]}" 2>/dev/null)"
IFS=',' read -r -a DEB_DEPENDS <<<"${deb_line#shlibs:Depends=}"

yaml_list() {
    local indent="$1"
    shift
    local item
    for item in "$@"; do
        item="${item# }"
        printf '%s- "%s"\n' "${indent}" "${item}"
    done
}

# --- package -----------------------------------------------------------------------------
config="${BUILD_DIR}/nfpm-lumaview.yaml"
{
    cat <<YAML
name: lumaview
arch: ${ARCH}
platform: linux
version: ${VERSION}
release: 1
section: graphics
priority: optional
maintainer: "${MAINTAINER}"
vendor: colorcube
homepage: https://github.com/colorcube/lumaview
license: GPL-3.0-or-later
description: |-
  Colour-managed image viewer for KDE Plasma on Wayland
  LumaView shows photos with their embedded ICC profile or CICP tag converted in 16 bit
  (LittleCMS 2) and hands them to KWin in a wide-gamut colour space, so they look right on
  calibrated wide-gamut monitors. AVIF, JPEG XL, 16-bit TIFF and PNG, JPEG, WebP, BMP, GIF and
  QOI; single image, filmstrip and tile grid. Read-only, no camera RAW.
rpm:
  summary: Colour-managed image viewer for KDE Plasma on Wayland
  group: Applications/Multimedia
contents:
YAML
    # Files only: directory entries would claim /usr/bin & co. in the RPM database.
    (cd "${stage}" && find . -type f | sort) | while read -r f; do
        printf '  - src: "%s"\n    dst: "%s"\n' "${stage}/${f#./}" "/${f#./}"
    done
    cat <<YAML
  - src: "${PROJECT_DIR}/LICENSE"
    dst: "/usr/share/doc/lumaview/copyright"
    packager: deb
  - src: "${PROJECT_DIR}/LICENSE"
    dst: "/usr/share/licenses/lumaview/LICENSE"
    packager: rpm
    type: license
overrides:
  deb:
    depends:
YAML
    yaml_list "      " "${DEB_DEPENDS[@]}"
    echo "  rpm:"
    echo "    depends:"
    yaml_list "      " "${RPM_DEPENDS[@]}"
} >"${config}"

mkdir -p "${DIST_DIR}"
for packager in deb rpm; do
    "${NFPM}" package --config "${config}" --packager "${packager}" --target "${DIST_DIR}/"
done
(cd "${DIST_DIR}" && shopt -s nullglob && f=(*.deb *.rpm) && ((${#f[@]})) && sha256sum "${f[@]}" >SHA256SUMS || true)
ls -lh "${DIST_DIR}"
