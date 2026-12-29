#!/usr/bin/env bash
# Builds the release packages in a Debian 13 container (podman or docker), like the release
# workflow does. Packages land in dist/. Arguments are passed on as environment, e.g.
#   scripts/build-packages-container.sh LUMAVIEW_MAINTAINER="Name <address>"
set -euo pipefail
PROJECT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
ENGINE="${ENGINE:-$(command -v podman || command -v docker)}"
env_args=()
for kv in "$@"; do
    env_args+=(-e "${kv}")
done
# Cargo's download cache survives between runs in a named volume.
"${ENGINE}" run --rm \
    -v "${PROJECT_DIR}:/src:Z" -v lumaview-cargo-registry:/root/.cargo/registry -v lumaview-cargo-git:/root/.cargo/git \
    -w /src -e BUILD_DIR=/src/build-pkg-debian13 -e DIST_DIR=/src/dist "${env_args[@]}" \
    docker.io/library/debian:13 bash -c "scripts/install-build-deps.sh && scripts/build-packages.sh"
