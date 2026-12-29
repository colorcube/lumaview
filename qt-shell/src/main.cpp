#include "MainWindow.h"

#include <KAboutData>
#include <KLocalizedString>

#include <QApplication>
#include <QCommandLineParser>
#include <QByteArray>
#include <QDir>
#include <QFileInfo>
#include <QIcon>
#include <QStandardPaths>
#include <QTimer>

namespace {

/// The Luma colour schemes (Luma Pro, Luma Studio; copies of LumaPrint's
/// apps/lumaprint-kde/resources/color-schemes) are offered in this process only: KDE finds colour
/// schemes in the "color-schemes" folder of each data directory, so share/lumaview next to the
/// binary (build tree) or above it (installed) is put first in XDG_DATA_DIRS. Before QApplication.
void addOwnColorSchemes() {
    const QDir dir = QFileInfo(QFileInfo(QStringLiteral("/proc/self/exe")).canonicalFilePath()).dir();
    for (const QString& candidate : {dir.filePath(QStringLiteral("../share/lumaview")),
                                     dir.filePath(QStringLiteral("share/lumaview"))}) {
        if (QDir(candidate + QStringLiteral("/color-schemes")).exists()) {
            QByteArray dirs = qgetenv("XDG_DATA_DIRS");
            if (dirs.isEmpty()) {
                dirs = QByteArrayLiteral("/usr/local/share:/usr/share"); // the XDG default
            }
            qputenv("XDG_DATA_DIRS", QDir::cleanPath(candidate).toLocal8Bit() + ':' + dirs);
            return;
        }
    }
}

} // namespace

int main(int argc, char** argv) {
    addOwnColorSchemes();
    QApplication app(argc, argv);

    // Register local build-dir and ~/.local/share/locale catalogs before any i18n() call
    // so both English and German system locales work out of the box.
    const QString appDirLocale = QCoreApplication::applicationDirPath() + QStringLiteral("/locale");
    if (QDir(appDirLocale).exists()) {
        KLocalizedString::addDomainLocaleDir(QByteArrayLiteral("lumaview"), appDirLocale);
    }
    const QString userLocale = QStandardPaths::writableLocation(QStandardPaths::GenericDataLocation) +
                               QStringLiteral("/locale");
    if (QDir(userLocale).exists()) {
        KLocalizedString::addDomainLocaleDir(QByteArrayLiteral("lumaview"), userLocale);
    }
    KLocalizedString::setApplicationDomain(QByteArrayLiteral("lumaview"));

    KAboutData aboutData(
        QStringLiteral("lumaview"),
        i18n("LumaView"),
        QStringLiteral(LUMAVIEW_VERSION),
        i18n("Fast, color-managed image viewer for KDE Plasma on Wayland"),
        KAboutLicense::GPL_V3,
        i18n("Copyright © 2026 LumaView Contributors"),
        i18n("Supports AVIF, JPEG XL, 16-bit TIFF/PNG, JPEG, WebP, BMP, GIF, and QOI with "
             "embedded ICC/CICP profiles via liblcms2 and wp_color_manager_v1. "
             "Strictly read-only; camera RAW files are excluded."),
        QStringLiteral("https://github.com/colorcube/lumaview"));
    aboutData.setDesktopFileName(QStringLiteral("de.colorcube.lumaview"));
    aboutData.addAuthor(QStringLiteral("René Fritz"), i18n("Architecture & Development"));
    KAboutData::setApplicationData(aboutData);

    app.setWindowIcon(QIcon::fromTheme(QStringLiteral("de.colorcube.lumaview"),
                                       QIcon(QStringLiteral(":/icons/de.colorcube.lumaview.svg"))));

    QCommandLineParser parser;
    aboutData.setupCommandLine(&parser);
    parser.addPositionalArgument(QStringLiteral("path"),
                                 i18n("Image file or folder to open immediately."),
                                 QStringLiteral("[path]"));
    parser.process(app);
    aboutData.processCommandLine(&parser);

    const QStringList args = parser.positionalArguments();
    const QString initialPath = args.isEmpty() ? QString() : args.first();

    auto* window = new lumaview::MainWindow(initialPath);
    window->show();

    // Developer aid for README screenshots: LUMAVIEW_SNAPSHOT=<dir> saves window.png and
    // viewport.png after a few seconds and quits; LUMAVIEW_SNAPSHOT_VIEW=single|filmstrip|grid.
    // Use a separate XDG_CONFIG_HOME: the settings are saved as usual.
    const QString snapshotDir = qEnvironmentVariable("LUMAVIEW_SNAPSHOT");
    if (!snapshotDir.isEmpty()) {
        QDir().mkpath(snapshotDir);
        window->resize(1400, 900);
        const QString view = qEnvironmentVariable("LUMAVIEW_SNAPSHOT_VIEW");
        const uint8_t mode = view == QLatin1String("grid")        ? 2
                             : view == QLatin1String("filmstrip") ? 1
                                                                  : 0;
        QTimer::singleShot(1500, window, [window, mode] { window->showViewMode(mode); });
        QTimer::singleShot(5000, window, [window, snapshotDir] { window->saveSnapshot(snapshotDir); });
        QTimer::singleShot(8000, qApp, [] { QCoreApplication::exit(0); });
    }

    return app.exec();
}
