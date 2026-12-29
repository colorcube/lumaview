#pragma once

#include <QByteArray>
#include <QColor>
#include <QPalette>
#include <QString>
#include <QStringList>
#include <cstdint>

namespace lumaview {

enum class BackgroundMode : uint8_t {
    FollowTheme = 0,
    StudioDark = 1,   // #191919
    MediumDark = 2,   // #282828
    NeutralGray = 3,  // #777777
    PureBlack = 4,    // #000000
    PureWhite = 5,    // #FFFFFF
    Custom = 6,
};

struct AppSettings {
    QString themeId = QStringLiteral("kde-system");
    BackgroundMode backgroundMode = BackgroundMode::StudioDark;
    QColor customBackgroundColor = QColor(0x19, 0x19, 0x19);
    uint8_t defaultViewMode = 0; // 0 = Single, 1 = Filmstrip, 2 = TileGrid
    float tileSizeLogical = 180.0f;
    bool upscaleSmallImages = false;
    bool showStatusBar = true;
    QStringList recentFiles;
    QStringList recentFolders;
    QByteArray windowGeometry;

    static constexpr int kMaxRecent = 12;

    static AppSettings load();
    void save() const;

    void addRecentFile(const QString& path);
    void addRecentFolder(const QString& dir);

    QColor effectiveBackgroundColor(const QPalette& themePalette) const;
};

} // namespace lumaview
