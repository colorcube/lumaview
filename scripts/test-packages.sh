#!/usr/bin/env bash
# Installs the packages from dist/ into fresh containers of each supported distribution with its
# own package manager (so every dependency must resolve) and starts the installed programs
# (lumaview --version offscreen, lumaview-cli --help). Usage: scripts/test-packages.sh [distro...]
#   distros: debian:13 ubuntu:26.04 fedora:44 fedora:45 opensuse/tumbleweed (default: all;
#   openSUSE only on x86_64: its Qt for ARM is built for OpenGL ES, and the image area needs
#   desktop OpenGL 3.3)
set -uo pipefail
PROJECT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
DIST_DIR="${DIST_DIR:-${PROJECT_DIR}/dist}"
ENGINE="${ENGINE:-$(command -v podman || command -v docker)}"
DISTROS=("$@")
if ((${#DISTROS[@]} == 0)); then
    DISTROS=(debian:13 ubuntu:26.04 fedora:44 fedora:45)
    [[ "$(uname -m)" == x86_64 ]] && DISTROS+=(opensuse/tumbleweed)
fi
case "$(uname -m)" in
    x86_64) DEB_ARCH=amd64 RPM_ARCH=x86_64 ;;
    aarch64) DEB_ARCH=arm64 RPM_ARCH=aarch64 ;;
esac

install_cmd() {
    case "$1" in
        debian:* | ubuntu:*)
            echo "export DEBIAN_FRONTEND=noninteractive; apt-get update -qq && apt-get install -y -qq ./dist/*_${DEB_ARCH}.deb >/dev/null" ;;
        fedora:*)
            echo "dnf install -y -q ./dist/*.${RPM_ARCH}.rpm" ;;
        opensuse/*)
            echo "zypper -n -q install --allow-unsigned-rpm ./dist/*.${RPM_ARCH}.rpm" ;;
    esac
}

failed=()
for distro in "${DISTROS[@]}"; do
    echo "=== ${distro}"
    image="docker.io/${distro}"
    [[ "${distro}" == */* ]] || image="docker.io/library/${distro}"
    if "${ENGINE}" run --rm -v "${DIST_DIR}:/work/dist:ro,Z" -w /work "${image}" \
        bash -c "set -e; export QT_QPA_PLATFORM=offscreen; $(install_cmd "${distro}"); lumaview --version; lumaview-cli --help >/dev/null; test -f /usr/share/lumaview/color-schemes/LumaProDark.colors"; then
        echo "ok: ${distro}"
    else
        failed+=("${distro}")
    fi
done
if ((${#failed[@]})); then
    echo "FAILED: ${failed[*]}"
    exit 1
fi
echo "all distributions passed"
