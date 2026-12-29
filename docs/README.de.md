<p align="center"><img src="../qt-shell/resources/icons/de.colorcube.lumaview.svg" width="112" alt="LumaView-Icon"></p>

# LumaView — Farbverwalteter Bildbetrachter für KDE Plasma

> **Sprache / Language:** Deutsch | [English](../README.md)

**LumaView** ist ein schneller, rein lesender Bildbetrachter für **KDE Plasma unter Wayland**, der Fotos in ihren **richtigen Farben** zeigt. Er rechnet das eingebettete ICC-Profil (oder die CICP-Angabe) in **16 Bit** mit LittleCMS 2 um. Das Ergebnis gibt er KWin in einem großen Farbraum, und KWin bildet diesen auf das Profil jedes Monitors ab.

**Warum?** Ich habe keinen Bildbetrachter gefunden, der Bilder mit Farbprofil unter Wayland richtig anzeigt. Unter X11 rechnet ein Betrachter selbst in das Monitorprofil um. Unter Wayland gehört der Monitor dem Compositor, also muss der Betrachter ihm sagen, in welchem Farbraum seine Pixel vorliegen. Genau das macht LumaView, über das Wayland-Farbmanagement-Protokoll (`wp_color_manager_v1`). Ein Foto in Adobe RGB oder Display P3 sieht dann in LumaView so aus wie in der Bildbearbeitung. Auf einem Wide-Gamut-Monitor werden seine satten Farben nicht auf sRGB beschnitten.

Außerdem öffnet LumaView die **modernen Formate**, die Kameras und Fotoprogramme heute schreiben:
- **AVIF** und **JPEG XL**, mit ICC und CICP, 10/12 Bit und HDR-Tonemapping;
- **16-Bit-TIFF und -PNG**;
- JPEG, WebP, BMP, GIF und QOI.

![LumaView – Einzelbild](images/lumaview-single-de.png)
*Einzelbild*

![LumaView – Einzelbild mit Filmstreifen](images/lumaview-filmstrip-de.png)
*Einzelbild mit Filmstreifen*

![LumaView – Ordner als Kacheln](images/lumaview-grid-de.png)
*Ordner als Kacheln*

## Funktionen

- **Durchgehendes Farbmanagement:**
  - Eingebettete ICC-v2/v4-Profile (RGB-Matrix/CLUT, Graustufen, CMYK) werden in **16 Bit** mit LittleCMS 2 umgerechnet. Ebenso CICP/NCLX-Angaben, mit HDR-PQ/HLG → SDR-Tonemapping.
  - Die Bildfläche ist eine eigene Wayland-Fläche. Sie ist mit einem großen Farbraum gekennzeichnet: `Rec. 2020`, `Display P3`, `Adobe RGB` oder `sRGB`, je nachdem, was der Compositor anbietet. Das Fenster drumherum bleibt sRGB, die Plasma-Oberfläche behält also ihre normalen Farben.
  - **KWin** bildet diesen Farbraum auf das ICC-Profil jedes Monitors ab, etwa auf ein mit [KelvinCal](https://github.com/colorcube/kelvincal) gemessenes Profil.
  - *Hilfe → Farbmanagement- & Wayland-Status…* zeigt, was der Compositor kann und welchen Farbraum LumaView nutzt.
- **Moderne Bildformate mit reinen Rust-Decodern:**
  - AVIF: 8/10/12 Bit, ICC & CICP, Drehung und Spiegelung, Alpha.
  - JPEG XL: parallel dekodiert, ICC & CICP, Alpha.
  - PNG: 8/16 Bit, `iCCP`, `cICP`. TIFF: 8/16 Bit.
  - JPEG, WebP, BMP, GIF und QOI.
- **Drei Ansichten:**
  - Einzelbild, Einzelbild mit Filmstreifen und der Ordner als Kacheln;
  - Zoom am Mauszeiger, 100 % und Einpassen, Verschieben, Vollbild.
- **Schneller Start:** Ein einzeln geöffnetes Bild wird sofort dekodiert. Den Ordner drumherum liest LumaView erst, wenn du blätterst oder zu Filmstreifen oder Kacheln wechselst. Vorschaubilder werden auf der Platte zwischengespeichert.
- **Drag & Drop:** Ein Bild aufs Fenster ziehen zeigt es an; sein Ordner füllt Filmstreifen und Kacheln. Ein Ordner erscheint als Kacheln.
- **Rein lesend, keine Kamera-RAWs:** LumaView ändert, speichert und löscht nie etwas. RAW-Dateien lässt es aus, auch als `.tif` getarnte DNG-/CFA-Dateien.
- **Native KDE-Plasma-6-Anwendung:**
  - Deutsch und Englisch;
  - KDE-Farbschemata, darunter die mit LumaPrint und LumaZine geteilten Luma-Schemata *Luma Pro* und *Luma Studio*;
  - einstellbarer Hintergrund der Bildfläche;
  - anpassbare Kurzbefehle.
- **`lumaview-cli`:** Befehle für die Kommandozeile: Bildinformationen, Ordner-Scan und Dekodier-Benchmark. Außerdem erzeugt es eine farbverwaltete PNG-Vorschau und gibt die Wayland-Farbdiagnose aus.

## Die Luma-Familie

LumaView gehört zu einer kleinen Familie farbverwalteter Foto-Werkzeuge für Linux und KDE Plasma:

| | |
| :--- | :--- |
| [**LumaPrint**](https://github.com/colorcube/lumaprint) | Fine-Art-Drucklayout mit Softproof und 16-Bit-ICC-Farbmanagement über CUPS |
| [**LumaZine**](https://github.com/colorcube/lumazine) | Fotozines und rückendrahtgeheftete Hefte, aufgebaut auf LumaPrint |
| **LumaView** | Farbverwalteter Bildbetrachter für Wayland |
| [**KelvinCal**](https://github.com/colorcube/kelvincal) | Monitorkalibrierung für KDE Plasma unter Wayland. Stellt den Monitor per DDC/CI ein, misst ein ICC-Profil mit ArgyllCMS und aktiviert es in KWin |

KelvinCal gibt dem Monitor das richtige Profil, und LumaView zeigt die Fotos damit. LumaPrint und LumaZine drucken sie.

## Ansichten & Bedienung

| Taste | Aktion |
| :--- | :--- |
| `1` / `2` / `3` | Einzelbild / Einzelbild mit Filmstreifen / Ordner als Kacheln |
| Mausrad, `+` / `-` | Zoom am Mauszeiger |
| `0` oder `F` / `Strg+0` | Einpassen / 100 % (Doppelklick wechselt zwischen beiden) |
| Ziehen mit linker oder mittlerer Maustaste | Verschieben |
| `←` / `→`, `Leertaste`, `Bild↑` / `Bild↓` | Voriges / nächstes Bild |
| `F11` | Vollbild |
| `Strg+O`, `Strg+Umschalt+O` | Bild öffnen, Ordner öffnen |
| `Strg+I` | Bildinformationen |

## Installation

**Pakete:** Jedes [Release](https://github.com/colorcube/lumaview/releases) enthält ein `.rpm` und ein `.deb`, für x86_64 und aarch64. Gebaut werden sie unter Debian 13. Getestet sind sie unter Debian 13, Ubuntu 26.04, Fedora 44 und 45 sowie openSUSE Tumbleweed.

```bash
sudo dnf install ./lumaview-*.x86_64.rpm          # Fedora
sudo zypper install ./lumaview-*.x86_64.rpm       # openSUSE
sudo apt install ./lumaview_*_amd64.deb           # Debian, Ubuntu
```

**Voraussetzungen:** KDE Plasma 6 unter Wayland. Für das Farbmanagement braucht KWin das Wayland-Farbmanagement-Protokoll. Ohne dieses, etwa unter X11, zeigt LumaView die Bilder in sRGB.

**Aus den Quellen:** Du brauchst:
- Rust (siehe `rust-version` in `Cargo.toml`), CMake und einen C++20-Compiler;
- Qt 6.6+;
- die Entwicklerpakete von KDE Frameworks 6: XmlGui, ConfigWidgets, ColorScheme, CoreAddons, I18n, WidgetsAddons;
- LittleCMS 2 und die Wayland-Client-Header.

```bash
./scripts/install-local.sh      # baut und installiert nach ~/.local
./scripts/uninstall-local.sh
```

Zeigt Plasma nach der Installation noch ein altes Icon, siehe [den KDE-Icon-Cache](#der-kde-icon-cache).

### Der KDE-Icon-Cache

Plasma speichert gezeichnete Icons in `~/.cache/icon-cache.kcache`. So übernimmt es ein geändertes Programm-Icon:

```bash
rm ~/.cache/icon-cache.kcache
kbuildsycoca6 --noincremental
systemctl --user restart plasma-plasmashell
```

## Lizenz

GPL-3.0-or-later
