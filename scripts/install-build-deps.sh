#!/usr/bin/env bash
# Installs what building LumaView needs on Debian 13+ / Ubuntu 26.04+ (as root): compiler, CMake,
# Qt 6, KDE Frameworks 6, LittleCMS 2, Wayland and, if cargo is missing, Rust via rustup (the
# distributions' compilers are older than rust-version in Cargo.toml). Used by
# scripts/build-packages-container.sh and the workflows.
set -euo pipefail
export DEBIAN_FRONTEND=noninteractive
apt-get update -qq
apt-get install -y -qq --no-install-recommends \
    ca-certificates curl git file cmake ninja-build g++ pkg-config dpkg-dev gettext \
    liblcms2-dev libwayland-dev qt6-base-dev libgl-dev libegl-dev libxkbcommon-dev \
    libkf6xmlgui-dev libkf6configwidgets-dev libkf6colorscheme-dev libkf6coreaddons-dev \
    libkf6i18n-dev libkf6widgetsaddons-dev >/dev/null
if ! command -v cargo >/dev/null && [ ! -x "${HOME}/.cargo/bin/cargo" ]; then
    curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs |
        sh -s -- -y -q --profile minimal --default-toolchain stable
fi
