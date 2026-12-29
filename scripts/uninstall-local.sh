#!/usr/bin/env bash
set -euo pipefail

PREFIX="${HOME}/.local"
rm -f "${PREFIX}/bin/lumaview"
rm -f "${PREFIX}/bin/lumaview-cli"
rm -f "${PREFIX}/share/applications/de.colorcube.lumaview.desktop"
rm -f "${PREFIX}/share/icons/hicolor/scalable/apps/de.colorcube.lumaview.svg"
rm -f "${PREFIX}/share/metainfo/de.colorcube.lumaview.metainfo.xml"
rm -f "${PREFIX}/share/locale/de/LC_MESSAGES/lumaview.mo"

echo "✓ LumaView removed from ${PREFIX}"
