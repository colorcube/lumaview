#include "AppSettings.h"

#include <QSettings>

namespace lumaview {

static QString backgroundModeToString(BackgroundMode mode) {
    switch (mode) {
    case BackgroundMode::FollowTheme:
        return QStringLiteral("theme");
    case BackgroundMode::StudioDark:
        return QStringLiteral("studio-dark");
    case BackgroundMode::MediumDark:
        return QStringLiteral("medium-dark");
    case BackgroundMode::NeutralGray:
        return QStringLiteral("neutral-gray");
    case BackgroundMode::PureBlack:
        return QStringLiteral("black");
    case BackgroundMode::PureWhite:
        return QStringLiteral("white");
    case BackgroundMode::Custom:
        return QStringLiteral("custom");
    }
    return QStringLiteral("studio-dark");
}

static BackgroundMode backgroundModeFromString(const QString& s) {
    if (s == QLatin1String("theme"))
        return BackgroundMode::FollowTheme;
    if (s == QLatin1String("medium-dark"))
        return BackgroundMode::MediumDark;
    if (s == QLatin1String("neutral-gray"))
        return BackgroundMode::NeutralGray;
    if (s == QLatin1String("black"))
        return BackgroundMode::PureBlack;
    if (s == QLatin1String("white"))
        return BackgroundMode::PureWhite;
    if (s == QLatin1String("custom"))
        return BackgroundMode::Custom;
    return BackgroundMode::StudioDark;
}

AppSettings AppSettings::load() {
    QSettings s(QSettings::IniFormat, QSettings::UserScope, QStringLiteral("lumaview"),
                QStringLiteral("lumaviewrc"));
    AppSettings cfg;
    cfg.themeId = s.value(QStringLiteral("Appearance/ThemeId"), cfg.themeId).toString();
    cfg.backgroundMode = backgroundModeFromString(
        s.value(QStringLiteral("Appearance/BackgroundMode"),
                backgroundModeToString(cfg.backgroundMode))
            .toString());
    const QColor savedColor(
        s.value(QStringLiteral("Appearance/CustomBackground"), QStringLiteral("#191919"))
            .toString());
    if (savedColor.isValid()) {
        cfg.customBackgroundColor = savedColor;
    }
    cfg.defaultViewMode = static_cast<uint8_t>(
        s.value(QStringLiteral("View/DefaultMode"), 0).toUInt());
    if (cfg.defaultViewMode > 2) {
        cfg.defaultViewMode = 0;
    }
    cfg.tileSizeLogical = s.value(QStringLiteral("View/TileSize"), 180.0f).toFloat();
    cfg.upscaleSmallImages = s.value(QStringLiteral("View/UpscaleSmallImages"), false).toBool();
    cfg.showStatusBar = s.value(QStringLiteral("View/ShowStatusBar"), true).toBool();
    cfg.recentFiles = s.value(QStringLiteral("Recent/Files")).toStringList();
    cfg.recentFolders = s.value(QStringLiteral("Recent/Folders")).toStringList();
    cfg.windowGeometry = s.value(QStringLiteral("Window/Geometry")).toByteArray();
    return cfg;
}

void AppSettings::save() const {
    QSettings s(QSettings::IniFormat, QSettings::UserScope, QStringLiteral("lumaview"),
                QStringLiteral("lumaviewrc"));
    s.setValue(QStringLiteral("Appearance/ThemeId"), themeId);
    s.setValue(QStringLiteral("Appearance/BackgroundMode"),
               backgroundModeToString(backgroundMode));
    s.setValue(QStringLiteral("Appearance/CustomBackground"),
               customBackgroundColor.name(QColor::HexRgb));
    s.setValue(QStringLiteral("View/DefaultMode"), static_cast<unsigned>(defaultViewMode));
    s.setValue(QStringLiteral("View/TileSize"), tileSizeLogical);
    s.setValue(QStringLiteral("View/UpscaleSmallImages"), upscaleSmallImages);
    s.setValue(QStringLiteral("View/ShowStatusBar"), showStatusBar);
    s.setValue(QStringLiteral("Recent/Files"), recentFiles);
    s.setValue(QStringLiteral("Recent/Folders"), recentFolders);
    s.setValue(QStringLiteral("Window/Geometry"), windowGeometry);
    s.sync();
}

void AppSettings::addRecentFile(const QString& path) {
    recentFiles.removeAll(path);
    recentFiles.prepend(path);
    while (recentFiles.size() > kMaxRecent) {
        recentFiles.removeLast();
    }
}

void AppSettings::addRecentFolder(const QString& dir) {
    recentFolders.removeAll(dir);
    recentFolders.prepend(dir);
    while (recentFolders.size() > kMaxRecent) {
        recentFolders.removeLast();
    }
}

QColor AppSettings::effectiveBackgroundColor(const QPalette& themePalette) const {
    switch (backgroundMode) {
    case BackgroundMode::FollowTheme:
        return themePalette.color(QPalette::Window);
    case BackgroundMode::StudioDark:
        return QColor(0x19, 0x19, 0x19);
    case BackgroundMode::MediumDark:
        return QColor(0x28, 0x28, 0x28);
    case BackgroundMode::NeutralGray:
        return QColor(0x77, 0x77, 0x77);
    case BackgroundMode::PureBlack:
        return QColor(0x00, 0x00, 0x00);
    case BackgroundMode::PureWhite:
        return QColor(0xFF, 0xFF, 0xFF);
    case BackgroundMode::Custom:
        return customBackgroundColor.isValid() ? customBackgroundColor : QColor(0x19, 0x19, 0x19);
    }
    return QColor(0x19, 0x19, 0x19);
}

} // namespace lumaview
