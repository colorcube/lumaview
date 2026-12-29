#pragma once

#include "AppSettings.h"
#include "lumaview_ffi.h"

#include <KXmlGuiWindow>
#include <QActionGroup>
#include <QColorSpace>
#include <QList>
#include <QPair>

class KColorSchemeManager;
class QAction;
class QLabel;
class QMenu;
class QSocketNotifier;

namespace lumaview {

class ViewportWindow;

class MainWindow : public KXmlGuiWindow {
    Q_OBJECT
public:
    explicit MainWindow(const QString& initialPath = QString(), QWidget* parent = nullptr);
    ~MainWindow() override;

    /// Developer aid: saves window.png (window with the viewport) and viewport.png into `dir`.
    void saveSnapshot(const QString& dir);
    /// Developer aid: 0 single image, 1 filmstrip, 2 tile grid.
    void showViewMode(uint8_t mode) { setViewMode(mode); }

protected:
    void showEvent(QShowEvent* event) override;
    void resizeEvent(QResizeEvent* event) override;
    void keyPressEvent(QKeyEvent* event) override;
    void closeEvent(QCloseEvent* event) override;
    void dragEnterEvent(QDragEnterEvent* event) override;
    void dropEvent(QDropEvent* event) override;

private:
    void syncViewportSubsurface();
    void buildMenusAndActions();
    void rebuildRecentMenu();
    void applyTheme(const QString& themeId);
    void applyBackground(BackgroundMode mode, const QColor& custom = QColor());
    void setViewMode(uint8_t mode);
    void openImageDialog();
    void openFolderDialog();
    void openPath(const QString& path);
    bool openDropped(const QList<QUrl>& urls);
    void showImageInfoDialog();
    void showColorManagementDialog();
    void showConfigureDialog();
    void showShortcutsDialog();
    void showAboutDialog();
    void toggleFullscreen(bool enabled);
    void handleViewportKey(QKeyEvent* event);
    void pollEngineEvents();
    void updateStatusAndTitle();
    void checkAndShowErrors();
    QList<QPair<QString, QString>> collectAvailableThemes() const;
    QColorSpace chooseInitialSurfaceColorSpace() const;

    LumaViewHandle* m_handle = nullptr;
    LumaViewWaylandDiagnostics m_waylandDiag{};
    AppSettings m_settings;

    ViewportWindow* m_viewport = nullptr;
    QWidget* m_viewportContainer = nullptr;
    QSocketNotifier* m_wakeupNotifier = nullptr;
    KColorSchemeManager* m_schemeManager = nullptr;

    QMenu* m_recentMenu = nullptr;
    QAction* m_actSingle = nullptr;
    QAction* m_actFilmstrip = nullptr;
    QAction* m_actTileGrid = nullptr;
    QAction* m_actFullscreen = nullptr;
    QAction* m_actStatusBar = nullptr;
    QActionGroup* m_viewGroup = nullptr;
    QActionGroup* m_themeGroup = nullptr;
    QActionGroup* m_bgGroup = nullptr;

    QLabel* m_statusFile = nullptr;
    QLabel* m_statusImage = nullptr;
    QLabel* m_statusProfile = nullptr;
    QLabel* m_statusDisplay = nullptr;
    QLabel* m_statusZoom = nullptr;

    uint8_t m_lastReportedError = 0;
    uint8_t m_lastImageViewMode = LUMAVIEW_VIEW_SINGLE;
};

} // namespace lumaview
