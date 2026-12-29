#include "MainWindow.h"
#include "SettingsDialog.h"
#include "ViewportWindow.h"

#include <KAboutApplicationDialog>
#include <KAboutData>
#include <KActionCollection>
#include <KColorScheme>
#include <KColorSchemeManager>
#include <KColorSchemeModel>
#include <KHelpMenu>
#include <KLocalizedString>
#include <KShortcutsDialog>

#include <QAbstractItemModel>
#include <QAction>
#include <QApplication>
#include <QCloseEvent>
#include <QColorDialog>
#include <QDragEnterEvent>
#include <QDropEvent>
#include <QFileDialog>
#include <QFileInfo>
#include <QKeyEvent>
#include <QLabel>
#include <QLocale>
#include <QMenu>
#include <QMenuBar>
#include <QMessageBox>
#include <QMimeData>
#include <QModelIndex>
#include <QPainter>
#include <QResizeEvent>
#include <QShowEvent>
#include <QSocketNotifier>
#include <QStatusBar>
#include <QStyle>
#include <QStyleFactory>
#include <QTimer>
#include <QUrl>

#include <cmath>
#include <vector>

namespace lumaview {

namespace {

QString ffiStr(size_t (*fn)(const LumaViewHandle*, char*, size_t), const LumaViewHandle* h) {
    if (!h)
        return {};
    std::vector<char> buf(512, '\0');
    const size_t needed = fn(h, buf.data(), buf.size());
    if (needed == 0)
        return {};
    if (needed >= buf.size()) {
        buf.resize(needed + 1, '\0');
        fn(h, buf.data(), buf.size());
    }
    return QString::fromUtf8(buf.data());
}

QColorSpace displaySpaceToQt(uint8_t space) {
    switch (space) {
    case LUMAVIEW_SPACE_DISPLAY_P3:
        return QColorSpace(QColorSpace::DisplayP3);
    case LUMAVIEW_SPACE_ADOBE_RGB:
        return QColorSpace(QColorSpace::AdobeRgb);
    case LUMAVIEW_SPACE_REC2020_SRGB:
        return QColorSpace(QColorSpace::Primaries::Bt2020, QColorSpace::TransferFunction::SRgb);
    default:
        return QColorSpace(QColorSpace::SRgb);
    }
}

QString displaySpaceLabel(uint8_t space) {
    switch (space) {
    case LUMAVIEW_SPACE_DISPLAY_P3:
        return QStringLiteral("Display P3");
    case LUMAVIEW_SPACE_ADOBE_RGB:
        return QStringLiteral("Adobe RGB (1998)");
    case LUMAVIEW_SPACE_REC2020_SRGB:
        return QStringLiteral("Rec.2020 (sRGB TRC)");
    default:
        return QStringLiteral("sRGB IEC61966-2.1");
    }
}

QString gamutLabel(uint8_t gamut) {
    switch (gamut) {
    case 1:
        return QStringLiteral("sRGB");
    case 2:
        return QStringLiteral("Display P3");
    case 3:
        return QStringLiteral("Adobe RGB (1998)");
    case 4:
        return QStringLiteral("BT.2020");
    default:
        return i18n("Unknown");
    }
}

/// Theme ids saved before the Luma colour schemes: the own "Studio Pro" palettes became Luma Pro.
QString takeOverOldThemeId(const QString& themeId) {
    if (themeId == QLatin1String("pro-dark")) {
        return QStringLiteral("scheme:LumaProDark");
    }
    if (themeId == QLatin1String("pro-medium")) {
        return QStringLiteral("scheme:LumaProMedium");
    }
    return themeId;
}

} // namespace

MainWindow::MainWindow(const QString& initialPath, QWidget* parent) : KXmlGuiWindow(parent) {
    setAcceptDrops(true);
    setWindowTitle(i18n("LumaView"));
    resize(1280, 820);

    m_settings = AppSettings::load();
    m_settings.themeId = takeOverOldThemeId(m_settings.themeId);
    m_schemeManager = KColorSchemeManager::instance();
    // LumaView keeps the theme in its own settings (also chosen in the settings dialog).
    m_schemeManager->setAutosaveChanges(false);

    // Probe Wayland wp_color_manager_v1 capabilities automatically (KWin handles monitor ICC).
    m_waylandDiag = lumaview_probe_wayland();
    const uint8_t initialSpace = m_waylandDiag.recommended_space;
    m_handle = lumaview_create(initialSpace);
    m_lastImageViewMode = (m_settings.defaultViewMode == LUMAVIEW_VIEW_FILMSTRIP)
                              ? LUMAVIEW_VIEW_FILMSTRIP
                              : LUMAVIEW_VIEW_SINGLE;
    lumaview_set_view_mode(m_handle, m_settings.defaultViewMode);
    lumaview_set_tile_size_logical(m_handle, m_settings.tileSizeLogical);
    lumaview_set_upscale_small_images(m_handle, m_settings.upscaleSmallImages);

    // Status bar widgets
    auto* sb = statusBar();
    m_statusFile = new QLabel(sb);
    m_statusImage = new QLabel(sb);
    m_statusProfile = new QLabel(sb);
    m_statusDisplay = new QLabel(sb);
    m_statusZoom = new QLabel(sb);
    for (QLabel* lbl : {m_statusImage, m_statusProfile, m_statusDisplay, m_statusZoom}) {
        lbl->setContentsMargins(8, 0, 8, 0);
    }
    sb->addWidget(m_statusFile, 1);
    sb->addPermanentWidget(m_statusImage);
    sb->addPermanentWidget(m_statusProfile);
    sb->addPermanentWidget(m_statusDisplay);
    sb->addPermanentWidget(m_statusZoom);
    sb->setVisible(m_settings.showStatusBar);

    // Build window chrome (menu bar, status bar, geometry) BEFORE creating the native
    // Wayland subsurface container so the subsurface is placed directly below the menu bar.
    buildMenusAndActions();

    if (!m_settings.windowGeometry.isEmpty()) {
        restoreGeometry(m_settings.windowGeometry);
    }

    const QColorSpace surfaceCs = chooseInitialSurfaceColorSpace();
    m_viewport = new ViewportWindow(m_handle, surfaceCs);
    m_viewport->setEmptyMessage(
        i18n("Open an image (Ctrl+O) or a folder (Ctrl+Shift+O), or drag files here.\n"
             "Supported: AVIF, JPEG XL, JPEG, PNG, TIFF, WebP, BMP, GIF, QOI (no RAW)."));
    m_viewportContainer = QWidget::createWindowContainer(m_viewport, this);
    m_viewportContainer->setFocusPolicy(Qt::StrongFocus);
    m_viewportContainer->setAcceptDrops(true);
    setCentralWidget(m_viewportContainer);

    applyTheme(m_settings.themeId);
    applyBackground(m_settings.backgroundMode, m_settings.customBackgroundColor);

    // Event-driven wakeup from the Rust background decoder thread via Linux eventfd.
    const int fd = lumaview_wakeup_fd(m_handle);
    if (fd >= 0) {
        m_wakeupNotifier = new QSocketNotifier(fd, QSocketNotifier::Read, this);
        connect(m_wakeupNotifier, &QSocketNotifier::activated, this, &MainWindow::pollEngineEvents);
    }

    connect(m_viewport, &ViewportWindow::keyPressed, this, &MainWindow::handleViewportKey);
    connect(m_viewport, &ViewportWindow::urlsDropped, this, &MainWindow::openDropped);
    connect(m_viewport, &ViewportWindow::viewStateChanged, this, &MainWindow::updateStatusAndTitle);
    connect(m_viewport, &ViewportWindow::toggleFullscreenRequested, this,
            [this]() { toggleFullscreen(!isFullScreen()); });
    connect(m_viewport, &ViewportWindow::tileGridRequested, this,
            [this]() { setViewMode(LUMAVIEW_VIEW_TILE_GRID); });
    connect(m_viewport, &ViewportWindow::imageViewRequested, this,
            [this]() { setViewMode(m_lastImageViewMode); });
    connect(m_viewport, &ViewportWindow::tileSizeWheelChanged, this, [this](float sz) {
        m_settings.tileSizeLogical = sz;
    });
    connect(m_viewport, &ViewportWindow::colorSpaceChangedOnSurface, this,
            [this](const QColorSpace&) {
                // Keep liblcms2 and the Wayland subsurface strictly in sync on the same handoff space.
                updateStatusAndTitle();
            });

    if (!initialPath.isEmpty()) {
        openPath(initialPath);
    }
    updateStatusAndTitle();
}

MainWindow::~MainWindow() {
    if (m_wakeupNotifier) {
        m_wakeupNotifier->setEnabled(false);
        delete m_wakeupNotifier;
        m_wakeupNotifier = nullptr;
    }
    if (m_viewport) {
        m_viewport->disconnect(this);
    }
    // Destroy viewport GL resources before releasing the Rust handle.
    delete m_viewportContainer;
    m_viewportContainer = nullptr;
    m_viewport = nullptr;
    if (m_handle) {
        lumaview_destroy(m_handle);
        m_handle = nullptr;
    }
}

QColorSpace MainWindow::chooseInitialSurfaceColorSpace() const {
    return displaySpaceToQt(m_waylandDiag.recommended_space);
}

QList<QPair<QString, QString>> MainWindow::collectAvailableThemes() const {
    QList<QPair<QString, QString>> list;
    list.append({QStringLiteral("kde-system"), i18n("System Default (KDE Plasma)")});
    if (m_schemeManager) {
        // The KDE colour schemes, the Luma schemes (Luma Pro, Luma Studio) among them.
        auto* model = m_schemeManager->model();
        for (int row = 1; row < model->rowCount(); ++row) {
            const QModelIndex index = model->index(row, 0);
            const QString id = index.data(KColorSchemeModel::IdRole).toString();
            const QString name = index.data(KColorSchemeModel::NameRole).toString();
            if (!id.isEmpty() && !name.isEmpty()) {
                list.append({QStringLiteral("scheme:") + id, name});
            }
        }
    }
    return list;
}

void MainWindow::buildMenusAndActions() {
    auto* ac = actionCollection();
    auto* bar = menuBar();
    bar->clear();

    // ---- 1. File / Datei ----
    auto* fileMenu = bar->addMenu(i18n("&File"));

    auto* actOpen = ac->addAction(QStringLiteral("file_open"), this, &MainWindow::openImageDialog);
    actOpen->setText(i18n("&Open Image…"));
    actOpen->setIcon(QIcon::fromTheme(QStringLiteral("document-open")));
    ac->setDefaultShortcut(actOpen, QKeySequence::Open);
    fileMenu->addAction(actOpen);

    auto* actOpenDir =
        ac->addAction(QStringLiteral("file_open_folder"), this, &MainWindow::openFolderDialog);
    actOpenDir->setText(i18n("Open &Folder…"));
    actOpenDir->setIcon(QIcon::fromTheme(QStringLiteral("folder-open")));
    ac->setDefaultShortcut(actOpenDir, QKeySequence(Qt::CTRL | Qt::SHIFT | Qt::Key_O));
    fileMenu->addAction(actOpenDir);

    m_recentMenu = fileMenu->addMenu(QIcon::fromTheme(QStringLiteral("document-open-recent")),
                                     i18n("Open &Recent"));
    rebuildRecentMenu();

    fileMenu->addSeparator();

    auto* actInfo =
        ac->addAction(QStringLiteral("file_info"), this, &MainWindow::showImageInfoDialog);
    actInfo->setText(i18n("Image &Information…"));
    actInfo->setIcon(QIcon::fromTheme(QStringLiteral("documentinfo")));
    ac->setDefaultShortcut(actInfo, QKeySequence(Qt::CTRL | Qt::Key_I));
    fileMenu->addAction(actInfo);

    fileMenu->addSeparator();

    auto* actQuit = ac->addAction(QStringLiteral("file_quit"), this, &QWidget::close);
    actQuit->setText(i18n("&Quit"));
    actQuit->setIcon(QIcon::fromTheme(QStringLiteral("application-exit")));
    ac->setDefaultShortcut(actQuit, QKeySequence::Quit);
    fileMenu->addAction(actQuit);

    // ---- 2. View / Ansicht ----
    auto* viewMenu = bar->addMenu(i18n("&View"));

    m_viewGroup = new QActionGroup(this);
    m_viewGroup->setExclusive(true);

    m_actSingle = ac->addAction(QStringLiteral("view_single"));
    m_actSingle->setText(i18n("&Single Image"));
    m_actSingle->setCheckable(true);
    m_actSingle->setIcon(QIcon::fromTheme(QStringLiteral("image-x-generic")));
    ac->setDefaultShortcut(m_actSingle, QKeySequence(Qt::Key_1));
    connect(m_actSingle, &QAction::triggered, this, [this]() { setViewMode(LUMAVIEW_VIEW_SINGLE); });
    m_viewGroup->addAction(m_actSingle);
    viewMenu->addAction(m_actSingle);

    m_actFilmstrip = ac->addAction(QStringLiteral("view_filmstrip"));
    m_actFilmstrip->setText(i18n("Single Image and &Filmstrip"));
    m_actFilmstrip->setCheckable(true);
    m_actFilmstrip->setIcon(QIcon::fromTheme(QStringLiteral("view-list-icons")));
    ac->setDefaultShortcut(m_actFilmstrip, QKeySequence(Qt::Key_2));
    connect(m_actFilmstrip, &QAction::triggered, this,
            [this]() { setViewMode(LUMAVIEW_VIEW_FILMSTRIP); });
    m_viewGroup->addAction(m_actFilmstrip);
    viewMenu->addAction(m_actFilmstrip);

    m_actTileGrid = ac->addAction(QStringLiteral("view_tile_grid"));
    m_actTileGrid->setText(i18n("Folder as &Tile Grid"));
    m_actTileGrid->setCheckable(true);
    m_actTileGrid->setIcon(QIcon::fromTheme(QStringLiteral("view-grid")));
    ac->setDefaultShortcut(m_actTileGrid, QKeySequence(Qt::Key_3));
    connect(m_actTileGrid, &QAction::triggered, this,
            [this]() { setViewMode(LUMAVIEW_VIEW_TILE_GRID); });
    m_viewGroup->addAction(m_actTileGrid);
    viewMenu->addAction(m_actTileGrid);

    switch (m_settings.defaultViewMode) {
    case LUMAVIEW_VIEW_FILMSTRIP:
        m_actFilmstrip->setChecked(true);
        break;
    case LUMAVIEW_VIEW_TILE_GRID:
        m_actTileGrid->setChecked(true);
        break;
    default:
        m_actSingle->setChecked(true);
        break;
    }

    viewMenu->addSeparator();

    auto* actZoomIn = ac->addAction(QStringLiteral("view_zoom_in"));
    actZoomIn->setText(i18n("Zoom &In"));
    actZoomIn->setIcon(QIcon::fromTheme(QStringLiteral("zoom-in")));
    ac->setDefaultShortcuts(actZoomIn, {QKeySequence::ZoomIn, QKeySequence(Qt::Key_Plus),
                                        QKeySequence(Qt::Key_Equal)});
    connect(actZoomIn, &QAction::triggered, this, [this]() {
        lumaview_zoom_step_center(m_handle, true);
        m_viewport->update();
        updateStatusAndTitle();
    });
    viewMenu->addAction(actZoomIn);

    auto* actZoomOut = ac->addAction(QStringLiteral("view_zoom_out"));
    actZoomOut->setText(i18n("Zoom &Out"));
    actZoomOut->setIcon(QIcon::fromTheme(QStringLiteral("zoom-out")));
    ac->setDefaultShortcuts(actZoomOut, {QKeySequence::ZoomOut, QKeySequence(Qt::Key_Minus)});
    connect(actZoomOut, &QAction::triggered, this, [this]() {
        lumaview_zoom_step_center(m_handle, false);
        m_viewport->update();
        updateStatusAndTitle();
    });
    viewMenu->addAction(actZoomOut);

    auto* actFit = ac->addAction(QStringLiteral("view_zoom_fit"));
    actFit->setText(i18n("&Fit to Window"));
    actFit->setIcon(QIcon::fromTheme(QStringLiteral("zoom-fit-best")));
    ac->setDefaultShortcuts(actFit, {QKeySequence(Qt::Key_0), QKeySequence(Qt::Key_F)});
    connect(actFit, &QAction::triggered, this, [this]() {
        lumaview_set_zoom_fit(m_handle);
        m_viewport->update();
        updateStatusAndTitle();
    });
    viewMenu->addAction(actFit);

    auto* act100 = ac->addAction(QStringLiteral("view_zoom_100"));
    act100->setText(i18n("&Actual Size (100%)"));
    act100->setIcon(QIcon::fromTheme(QStringLiteral("zoom-original")));
    ac->setDefaultShortcut(act100, QKeySequence(Qt::CTRL | Qt::Key_0));
    connect(act100, &QAction::triggered, this, [this]() {
        lumaview_set_zoom_100(m_handle);
        m_viewport->update();
        updateStatusAndTitle();
    });
    viewMenu->addAction(act100);

    viewMenu->addSeparator();

    auto* actPrev = ac->addAction(QStringLiteral("view_prev_image"));
    actPrev->setText(i18n("&Previous Image"));
    actPrev->setIcon(QIcon::fromTheme(QStringLiteral("go-previous")));
    ac->setDefaultShortcuts(actPrev, {QKeySequence(Qt::Key_Left), QKeySequence(Qt::Key_PageUp)});
    connect(actPrev, &QAction::triggered, this, [this]() {
        lumaview_prev_image(m_handle);
        m_viewport->update();
        updateStatusAndTitle();
    });
    viewMenu->addAction(actPrev);

    auto* actNext = ac->addAction(QStringLiteral("view_next_image"));
    actNext->setText(i18n("&Next Image"));
    actNext->setIcon(QIcon::fromTheme(QStringLiteral("go-next")));
    ac->setDefaultShortcuts(actNext, {QKeySequence(Qt::Key_Right), QKeySequence(Qt::Key_PageDown),
                                      QKeySequence(Qt::Key_Space)});
    connect(actNext, &QAction::triggered, this, [this]() {
        lumaview_next_image(m_handle);
        m_viewport->update();
        updateStatusAndTitle();
    });
    viewMenu->addAction(actNext);

    viewMenu->addSeparator();

    m_actFullscreen = ac->addAction(QStringLiteral("view_fullscreen"));
    m_actFullscreen->setText(i18n("F&ull Screen Mode"));
    m_actFullscreen->setCheckable(true);
    m_actFullscreen->setIcon(QIcon::fromTheme(QStringLiteral("view-fullscreen")));
    ac->setDefaultShortcut(m_actFullscreen, QKeySequence(Qt::Key_F11));
    connect(m_actFullscreen, &QAction::triggered, this, &MainWindow::toggleFullscreen);
    viewMenu->addAction(m_actFullscreen);

    m_actStatusBar = ac->addAction(QStringLiteral("view_statusbar"));
    m_actStatusBar->setText(i18n("Show &Statusbar"));
    m_actStatusBar->setCheckable(true);
    m_actStatusBar->setChecked(m_settings.showStatusBar);
    connect(m_actStatusBar, &QAction::toggled, this, [this](bool visible) {
        m_settings.showStatusBar = visible;
        statusBar()->setVisible(visible);
        m_settings.save();
    });
    viewMenu->addAction(m_actStatusBar);

    // ---- 3. Settings / Einstellungen ----
    auto* settingsMenu = bar->addMenu(i18n("&Settings"));

    auto* themeMenu =
        settingsMenu->addMenu(QIcon::fromTheme(QStringLiteral("preferences-desktop-color")),
                              i18n("&Theme"));
    m_themeGroup = new QActionGroup(this);
    m_themeGroup->setExclusive(true);
    for (const auto& entry : collectAvailableThemes()) {
        auto* a = themeMenu->addAction(entry.second);
        a->setCheckable(true);
        a->setData(entry.first);
        a->setChecked(entry.first == m_settings.themeId);
        connect(a, &QAction::triggered, this, [this, id = entry.first]() { applyTheme(id); });
        m_themeGroup->addAction(a);
    }

    auto* bgMenu =
        settingsMenu->addMenu(QIcon::fromTheme(QStringLiteral("fill-color")),
                              i18n("&Background Color"));
    m_bgGroup = new QActionGroup(this);
    m_bgGroup->setExclusive(true);
    const QList<QPair<BackgroundMode, QString>> bgItems = {
        {BackgroundMode::FollowTheme, i18n("Follow Theme")},
        {BackgroundMode::StudioDark, i18n("Studio Dark Gray (#191919)")},
        {BackgroundMode::MediumDark, i18n("Medium Dark Gray (#282828)")},
        {BackgroundMode::NeutralGray, i18n("Neutral Gray 50% (#777777)")},
        {BackgroundMode::PureBlack, i18n("Pure Black (#000000)")},
        {BackgroundMode::PureWhite, i18n("Pure White (#FFFFFF)")},
    };
    for (const auto& item : bgItems) {
        auto* a = bgMenu->addAction(item.second);
        a->setCheckable(true);
        a->setData(static_cast<int>(item.first));
        a->setChecked(m_settings.backgroundMode == item.first);
        connect(a, &QAction::triggered, this, [this, mode = item.first]() {
            applyBackground(mode);
        });
        m_bgGroup->addAction(a);
    }
    bgMenu->addSeparator();
    auto* actCustomBg = bgMenu->addAction(i18n("&Custom Color…"));
    actCustomBg->setCheckable(true);
    actCustomBg->setData(static_cast<int>(BackgroundMode::Custom));
    actCustomBg->setChecked(m_settings.backgroundMode == BackgroundMode::Custom);
    connect(actCustomBg, &QAction::triggered, this, [this]() {
        const QColor chosen = QColorDialog::getColor(m_settings.customBackgroundColor, this,
                                                     i18n("Choose Background Color"));
        if (chosen.isValid()) {
            applyBackground(BackgroundMode::Custom, chosen);
        }
    });
    m_bgGroup->addAction(actCustomBg);

    settingsMenu->addSeparator();

    auto* actConfig =
        ac->addAction(QStringLiteral("settings_configure"), this, &MainWindow::showConfigureDialog);
    actConfig->setText(i18n("&Configure LumaView…"));
    actConfig->setIcon(QIcon::fromTheme(QStringLiteral("configure")));
    ac->setDefaultShortcut(actConfig, QKeySequence(Qt::CTRL | Qt::SHIFT | Qt::Key_Comma));
    settingsMenu->addAction(actConfig);

    // ---- 4. Help / Hilfe ----
    auto* helpMenu = bar->addMenu(i18n("&Help"));

    auto* actShortcuts = ac->addAction(QStringLiteral("help_shortcuts"), this,
                                       &MainWindow::showShortcutsDialog);
    actShortcuts->setText(i18n("&Keyboard Shortcuts…"));
    actShortcuts->setIcon(QIcon::fromTheme(QStringLiteral("configure-shortcuts")));
    helpMenu->addAction(actShortcuts);

    auto* actCmsDiag = ac->addAction(QStringLiteral("help_color_management"), this,
                                     &MainWindow::showColorManagementDialog);
    actCmsDiag->setText(i18n("&Color Management && Wayland Status…"));
    actCmsDiag->setIcon(QIcon::fromTheme(QStringLiteral("preferences-desktop-display-color")));
    helpMenu->addAction(actCmsDiag);

    helpMenu->addSeparator();

    auto* actAbout =
        ac->addAction(QStringLiteral("help_about"), this, &MainWindow::showAboutDialog);
    actAbout->setText(i18n("&About LumaView"));
    actAbout->setIcon(QIcon::fromTheme(QStringLiteral("de.colorcube.lumaview")));
    helpMenu->addAction(actAbout);

    auto* khelp = new KHelpMenu(this, KAboutData::applicationData());
    auto* actAboutKde = helpMenu->addAction(QIcon::fromTheme(QStringLiteral("kde")),
                                            i18n("About &KDE"));
    connect(actAboutKde, &QAction::triggered, khelp, &KHelpMenu::aboutKDE);
}

void MainWindow::rebuildRecentMenu() {
    if (!m_recentMenu)
        return;
    m_recentMenu->clear();
    bool any = false;
    for (const QString& f : m_settings.recentFiles) {
        if (!QFileInfo::exists(f))
            continue;
        any = true;
        auto* a = m_recentMenu->addAction(QFileInfo(f).fileName());
        a->setToolTip(f);
        connect(a, &QAction::triggered, this, [this, f]() { openPath(f); });
    }
    if (!m_settings.recentFolders.isEmpty()) {
        if (any)
            m_recentMenu->addSeparator();
        for (const QString& d : m_settings.recentFolders) {
            if (!QFileInfo(d).isDir())
                continue;
            any = true;
            auto* a = m_recentMenu->addAction(QIcon::fromTheme(QStringLiteral("folder")), d);
            connect(a, &QAction::triggered, this, [this, d]() { openPath(d); });
        }
    }
    if (!any) {
        auto* empty = m_recentMenu->addAction(i18n("(No recent items)"));
        empty->setEnabled(false);
    }
}

void MainWindow::applyTheme(const QString& themeId) {
    m_settings.themeId = themeId;

    // Only KColorSchemeManager sets the palette (as in LumaPrint and LumaZine), no palette of our
    // own next to it.
    if (m_schemeManager) {
        QModelIndex index;
        if (themeId.startsWith(QLatin1String("scheme:"))) {
            index = m_schemeManager->indexForSchemeId(themeId.mid(7));
        } else if (themeId.startsWith(QLatin1String("kcs:"))) { // saved by older versions: the name
            index = m_schemeManager->indexForScheme(themeId.mid(4));
        }
        m_schemeManager->activateScheme(index); // an invalid index: the system scheme
        // Breeze gives the menu bar the header colours of the scheme as a palette of its own,
        // which it does not renew here when the scheme changes: polishing the window again
        // does, otherwise the menu bar kept the old colours until a restart.
        style()->unpolish(this);
        style()->polish(this);
    }

    if (m_themeGroup) {
        for (QAction* a : m_themeGroup->actions()) {
            a->setChecked(a->data().toString() == themeId);
        }
    }

    applyBackground(m_settings.backgroundMode, m_settings.customBackgroundColor);
    m_settings.save();
}

void MainWindow::applyBackground(BackgroundMode mode, const QColor& custom) {
    m_settings.backgroundMode = mode;
    if (custom.isValid()) {
        m_settings.customBackgroundColor = custom;
    }
    // The application palette: the window takes a new scheme over only once it is polished.
    const QPalette themePalette = QApplication::palette();
    const QColor bg = m_settings.effectiveBackgroundColor(themePalette);
    const bool isDark = bg.lightness() < 128;
    const QColor panel = isDark ? bg.lighter(118) : bg.darker(108);
    const QColor border = isDark ? bg.lighter(150) : bg.darker(125);
    const QColor text = isDark ? QColor(0xe8, 0xea, 0xee) : QColor(0x1f, 0x23, 0x28);

    if (m_viewport) {
        m_viewport->setUiColors(bg, panel, border);
        m_viewport->setTextColor(text);
        m_viewport->setAccentColor(themePalette.color(QPalette::Highlight));
    }
    if (m_bgGroup) {
        for (QAction* a : m_bgGroup->actions()) {
            a->setChecked(a->data().toInt() == static_cast<int>(mode));
        }
    }
    m_settings.save();
}

void MainWindow::setViewMode(uint8_t mode) {
    if (mode == LUMAVIEW_VIEW_SINGLE || mode == LUMAVIEW_VIEW_FILMSTRIP) {
        m_lastImageViewMode = mode;
    }
    lumaview_set_view_mode(m_handle, mode);
    if (m_actSingle && m_actFilmstrip && m_actTileGrid) {
        m_actSingle->setChecked(mode == LUMAVIEW_VIEW_SINGLE);
        m_actFilmstrip->setChecked(mode == LUMAVIEW_VIEW_FILMSTRIP);
        m_actTileGrid->setChecked(mode == LUMAVIEW_VIEW_TILE_GRID);
    }
    m_viewport->update();
    updateStatusAndTitle();
}

void MainWindow::openImageDialog() {
    const QString filter = i18n(
        "Supported Images (*.avif *.jxl *.jpg *.jpeg *.png *.tif *.tiff *.webp *.bmp *.gif *.qoi);;"
        "AVIF Images (*.avif);;JPEG XL Images (*.jxl);;TIFF Images (*.tif *.tiff);;"
        "PNG Images (*.png);;JPEG Images (*.jpg *.jpeg);;WebP Images (*.webp)");
    const QString startDir =
        m_settings.recentFiles.isEmpty() ? QString() : QFileInfo(m_settings.recentFiles.first()).absolutePath();
    const QString path = QFileDialog::getOpenFileName(this, i18n("Open Image"), startDir, filter);
    if (!path.isEmpty()) {
        openPath(path);
    }
}

void MainWindow::openFolderDialog() {
    const QString startDir =
        m_settings.recentFolders.isEmpty() ? QString() : m_settings.recentFolders.first();
    const QString dir = QFileDialog::getExistingDirectory(this, i18n("Open Folder"), startDir);
    if (!dir.isEmpty()) {
        openPath(dir);
    }
}

void MainWindow::openPath(const QString& path) {
    const QFileInfo fi(path);
    if (!fi.exists()) {
        QMessageBox::warning(this, i18n("LumaView"),
                             i18n("File or folder does not exist:\n%1", path));
        return;
    }

    m_lastReportedError = LUMAVIEW_ERR_NONE;
    m_viewport->clearThumbnailTextures();

    if (fi.isDir()) {
        const QByteArray utf8 = fi.absoluteFilePath().toUtf8();
        const int32_t count = lumaview_open_directory(m_handle, utf8.constData());
        if (count >= 0) {
            m_settings.addRecentFolder(fi.absoluteFilePath());
            m_settings.save();
            rebuildRecentMenu();
            if (lumaview_get_view_mode(m_handle) == LUMAVIEW_VIEW_SINGLE) {
                setViewMode(LUMAVIEW_VIEW_TILE_GRID);
            }
        }
    } else {
        const QByteArray utf8 = fi.absoluteFilePath().toUtf8();
        lumaview_open_file(m_handle, utf8.constData());
        m_settings.addRecentFile(fi.absoluteFilePath());
        m_settings.save();
        rebuildRecentMenu();
    }

    m_viewport->update();
    updateStatusAndTitle();
}

void MainWindow::pollEngineEvents() {
    const bool changed = lumaview_poll_events(m_handle);
    checkAndShowErrors();
    if (changed) {
        m_viewport->syncActiveTexture();
        updateStatusAndTitle();
    }
}

void MainWindow::checkAndShowErrors() {
    const LumaViewStatus st = lumaview_get_status(m_handle);
    if (st.error_code == LUMAVIEW_ERR_NONE || st.error_code == m_lastReportedError) {
        return;
    }
    m_lastReportedError = st.error_code;
    const QString detail = ffiStr(lumaview_get_last_error_detail, m_handle);
    QString msg;
    switch (st.error_code) {
    case LUMAVIEW_ERR_RAW_REJECTED:
        msg = i18n("Camera RAW files are not supported by LumaView.");
        break;
    case LUMAVIEW_ERR_UNSUPPORTED_FORMAT:
        msg = i18n("This image format is not supported by LumaView.");
        break;
    case LUMAVIEW_ERR_IO:
        msg = i18n("Could not read the image file.");
        break;
    default:
        msg = i18n("Failed to decode the image file.");
        break;
    }
    if (!detail.isEmpty()) {
        msg += QStringLiteral("\n\n") + detail;
    }
    QMessageBox::warning(this, i18n("Cannot Open Image"), msg);
}

void MainWindow::updateStatusAndTitle() {
    const LumaViewStatus st = lumaview_get_status(m_handle);
    const LumaViewActiveImageView img = lumaview_get_active_image(m_handle);

    const uint8_t currentMode = st.view_mode;
    if (m_actSingle && m_actFilmstrip && m_actTileGrid) {
        m_actSingle->setChecked(currentMode == LUMAVIEW_VIEW_SINGLE);
        m_actFilmstrip->setChecked(currentMode == LUMAVIEW_VIEW_FILMSTRIP);
        m_actTileGrid->setChecked(currentMode == LUMAVIEW_VIEW_TILE_GRID);
    }

    if (img.valid) {
        const QString name = ffiStr(lumaview_get_active_filename, m_handle);
        const QString fmt = ffiStr(lumaview_get_active_format, m_handle);
        const QString profile = ffiStr(lumaview_get_active_profile_name, m_handle);

        if (st.directory_scanned && st.total_entries > 1) {
            setWindowTitle(QStringLiteral("%1 (%2/%3) — LumaView")
                               .arg(name)
                               .arg(st.current_index + 1)
                               .arg(st.total_entries));
            m_statusFile->setText(QStringLiteral("%1  [%2 / %3]")
                                      .arg(name)
                                      .arg(st.current_index + 1)
                                      .arg(st.total_entries));
        } else {
            setWindowTitle(QStringLiteral("%1 — LumaView").arg(name));
            m_statusFile->setText(name);
        }

        m_statusImage->setText(QStringLiteral("%1 · %2 × %3 · %4 bit")
                                   .arg(fmt)
                                   .arg(img.width)
                                   .arg(img.height)
                                   .arg(img.bit_depth));
        m_statusProfile->setText(profile);
        m_statusDisplay->setText(QStringLiteral("→ %1").arg(displaySpaceLabel(img.display_space)));

        const int pct = static_cast<int>(std::lround(img.effective_zoom * 100.0f));
        m_statusZoom->setText(img.is_fit ? i18n("%1% (Fit)", pct) : QStringLiteral("%1%").arg(pct));
    } else if (st.is_loading) {
        m_statusFile->setText(i18n("Loading image…"));
        m_statusImage->clear();
        m_statusProfile->clear();
        m_statusDisplay->setText(QStringLiteral("→ %1").arg(displaySpaceLabel(st.display_space)));
        m_statusZoom->clear();
    } else {
        setWindowTitle(i18n("LumaView"));
        m_statusFile->setText(i18n("Ready"));
        m_statusImage->clear();
        m_statusProfile->clear();
        m_statusDisplay->setText(QStringLiteral("→ %1").arg(displaySpaceLabel(st.display_space)));
        m_statusZoom->clear();
    }
}

void MainWindow::showImageInfoDialog() {
    const LumaViewActiveImageView img = lumaview_get_active_image(m_handle);
    if (!img.valid) {
        QMessageBox::information(this, i18n("Image Information"), i18n("No image is currently open."));
        return;
    }
    const QString path = ffiStr(lumaview_get_active_path, m_handle);
    const QString fmt = ffiStr(lumaview_get_active_format, m_handle);
    const QString profile = ffiStr(lumaview_get_active_profile_name, m_handle);
    const QString cam = ffiStr(lumaview_get_active_camera_model, m_handle);
    const QString exp = ffiStr(lumaview_get_active_exposure_info, m_handle);
    const QString sizeStr = QLocale().formattedDataSize(static_cast<qint64>(img.file_size));

    QString text = i18n(
        "<b>File:</b> %1<br>"
        "<b>Format:</b> %2<br>"
        "<b>Dimensions:</b> %3 × %4 px<br>"
        "<b>Bit Depth:</b> %5 bit/channel<br>"
        "<b>Alpha Channel:</b> %6<br>"
        "<b>File Size:</b> %7<br>"
        "<b>Embedded Profile:</b> %8<br>"
        "<b>KWin Handoff Space:</b> %9",
        path.toHtmlEscaped(), fmt.toHtmlEscaped(), img.width, img.height, img.bit_depth,
        img.has_alpha ? i18n("Yes") : i18n("No"), sizeStr, profile.toHtmlEscaped(),
        displaySpaceLabel(img.display_space));

    if (!cam.isEmpty()) {
        text += i18n("<br><b>Camera:</b> %1", cam.toHtmlEscaped());
    }
    if (!exp.isEmpty()) {
        text += i18n("<br><b>Exposure:</b> %1", exp.toHtmlEscaped());
    }

    QMessageBox box(QMessageBox::Information, i18n("Image Information"), text, QMessageBox::Ok, this);
    box.setTextFormat(Qt::RichText);
    box.exec();
}

void MainWindow::showColorManagementDialog() {
    const LumaViewStatus st = lumaview_get_status(m_handle);
    const QString imgProfile =
        st.has_active_image ? ffiStr(lumaview_get_active_profile_name, m_handle) : i18n("(None)");

    const QString text =
        ki18n("<b>Color Management Pipeline</b><br><br>"
              "<b>Wayland Session:</b> %1<br>"
              "<b>wp_color_manager_v1:</b> %2<br>"
              "<b>Parametric Color Spaces:</b> %3<br>"
              "<b>Supported Primaries:</b> Display P3: %4 · Adobe RGB: %5 · BT.2020: %6<br>"
              "<b>Detected Output Gamut:</b> %7<br>"
              "<b>Monitor ICC Profile Managed by KWin:</b> %8<br>"
              "<b>Outputs Found:</b> %9<br><br>"
              "<b>Active OpenGL Surface Bits/Channel:</b> %10 bit (texture: GL_RGBA16)<br>"
              "<b>Active Handoff Space:</b> %11<br>"
              "<b>Active Image Source Profile:</b> %12<br><br>"
              "<i>LumaView transforms embedded ICC/CICP profiles in 16-bit precision via liblcms2 "
              "into the handoff space above. KWin applies each monitor's ICC profile automatically.</i>")
            .subs(m_waylandDiag.is_wayland ? i18n("Yes") : i18n("No (X11 / Fallback)"))
            .subs(m_waylandDiag.protocol_supported ? i18n("Active") : i18n("Unavailable"))
            .subs(m_waylandDiag.parametric_supported ? i18n("Yes") : i18n("No"))
            .subs(m_waylandDiag.supports_display_p3 ? i18n("Yes") : i18n("No"))
            .subs(m_waylandDiag.supports_adobe_rgb ? i18n("Yes") : i18n("No"))
            .subs(m_waylandDiag.supports_bt2020 ? i18n("Yes") : i18n("No"))
            .subs(gamutLabel(m_waylandDiag.detected_gamut))
            .subs(m_waylandDiag.has_icc_output_profile ? i18n("Yes") : i18n("No"))
            .subs(m_waylandDiag.output_count)
            .subs(m_viewport ? m_viewport->glRedBits() : 0)
            .subs(displaySpaceLabel(st.display_space))
            .subs(imgProfile.toHtmlEscaped())
            .toString();

    QMessageBox box(QMessageBox::Information, i18n("Color Management & Wayland Status"), text,
                    QMessageBox::Ok, this);
    box.setTextFormat(Qt::RichText);
    box.exec();
}

void MainWindow::showConfigureDialog() {
    SettingsDialog dlg(m_settings, collectAvailableThemes(), this);
    connect(&dlg, &SettingsDialog::clearCacheRequested, this, [this]() {
        lumaview_clear_disk_thumbnail_cache(m_handle);
        if (m_viewport) {
            m_viewport->clearThumbnailTextures();
        }
    });
    if (dlg.exec() == QDialog::Accepted) {
        m_settings = dlg.resultSettings();
        lumaview_set_tile_size_logical(m_handle, m_settings.tileSizeLogical);
        lumaview_set_upscale_small_images(m_handle, m_settings.upscaleSmallImages);
        applyTheme(m_settings.themeId);
        applyBackground(m_settings.backgroundMode, m_settings.customBackgroundColor);
        m_settings.save();
        m_viewport->update();
    }
}

void MainWindow::showShortcutsDialog() {
    KShortcutsDialog::showDialog(actionCollection(), KShortcutsEditor::LetterShortcutsAllowed, this);
}

void MainWindow::showAboutDialog() {
    KAboutApplicationDialog dlg(KAboutData::applicationData(), this);
    dlg.exec();
}

void MainWindow::toggleFullscreen(bool enabled) {
    if (enabled) {
        menuBar()->hide();
        statusBar()->hide();
        showFullScreen();
    } else {
        showNormal();
        menuBar()->show();
        statusBar()->setVisible(m_settings.showStatusBar);
    }
    if (m_actFullscreen) {
        m_actFullscreen->setChecked(enabled);
    }
    QTimer::singleShot(0, this, &MainWindow::syncViewportSubsurface);
}

void MainWindow::syncViewportSubsurface() {
    if (!m_viewport || !m_viewportContainer || !m_handle)
        return;
    m_viewportContainer->updateGeometry();
    const QSize sz = m_viewportContainer->size();
    if (sz.width() <= 0 || sz.height() <= 0)
        return;
    if (m_viewport->parent() == windowHandle()) {
        const QPoint topLeft = m_viewportContainer->mapTo(this, QPoint(0, 0));
        m_viewport->setGeometry(QRect(topLeft, sz));
    }
    const qreal dpr = m_viewport->devicePixelRatio();
    lumaview_set_viewport(m_handle,
                          static_cast<float>(std::max<long>(1, std::lround(sz.width() * dpr))),
                          static_cast<float>(std::max<long>(1, std::lround(sz.height() * dpr))),
                          static_cast<float>(dpr));
    m_viewport->requestUpdate();
}

void MainWindow::showEvent(QShowEvent* event) {
    KXmlGuiWindow::showEvent(event);
    QTimer::singleShot(0, this, &MainWindow::syncViewportSubsurface);
}

void MainWindow::resizeEvent(QResizeEvent* event) {
    KXmlGuiWindow::resizeEvent(event);
    QTimer::singleShot(0, this, &MainWindow::syncViewportSubsurface);
}

void MainWindow::keyPressEvent(QKeyEvent* event) {
    handleViewportKey(event);
    if (!event->isAccepted()) {
        KXmlGuiWindow::keyPressEvent(event);
    }
}

void MainWindow::handleViewportKey(QKeyEvent* event) {
    const int key = event->key();
    const Qt::KeyboardModifiers mods = event->modifiers();
    const uint8_t mode = lumaview_get_view_mode(m_handle);

    if (key == Qt::Key_Escape) {
        if (isFullScreen()) {
            toggleFullscreen(false);
            event->accept();
            return;
        }
        const LumaViewStatus st = lumaview_get_status(m_handle);
        if ((mode == LUMAVIEW_VIEW_SINGLE || mode == LUMAVIEW_VIEW_FILMSTRIP) &&
            (st.has_active_image || st.directory_scanned)) {
            setViewMode(LUMAVIEW_VIEW_TILE_GRID);
            event->accept();
            return;
        }
    }
    if (key == Qt::Key_F11) {
        toggleFullscreen(!isFullScreen());
        return;
    }
    if (key == Qt::Key_1 && mods == Qt::NoModifier) {
        setViewMode(LUMAVIEW_VIEW_SINGLE);
        return;
    }
    if (key == Qt::Key_2 && mods == Qt::NoModifier) {
        setViewMode(LUMAVIEW_VIEW_FILMSTRIP);
        return;
    }
    if (key == Qt::Key_3 && mods == Qt::NoModifier) {
        setViewMode(LUMAVIEW_VIEW_TILE_GRID);
        return;
    }
    if (mode == LUMAVIEW_VIEW_TILE_GRID) {
        if (key == Qt::Key_Left) {
            lumaview_navigate_grid_2d(m_handle, -1, 0);
            m_viewport->update();
            updateStatusAndTitle();
            return;
        }
        if (key == Qt::Key_Right) {
            lumaview_navigate_grid_2d(m_handle, 1, 0);
            m_viewport->update();
            updateStatusAndTitle();
            return;
        }
        if (key == Qt::Key_Up) {
            lumaview_navigate_grid_2d(m_handle, 0, -1);
            m_viewport->update();
            updateStatusAndTitle();
            return;
        }
        if (key == Qt::Key_Down) {
            lumaview_navigate_grid_2d(m_handle, 0, 1);
            m_viewport->update();
            updateStatusAndTitle();
            return;
        }
        if (key == Qt::Key_Return || key == Qt::Key_Enter) {
            setViewMode(m_lastImageViewMode);
            event->accept();
            return;
        }
    }
    if (key == Qt::Key_Plus || key == Qt::Key_Equal) {
        lumaview_zoom_step_center(m_handle, true);
        m_viewport->update();
        updateStatusAndTitle();
        return;
    }
    if (key == Qt::Key_Minus) {
        lumaview_zoom_step_center(m_handle, false);
        m_viewport->update();
        updateStatusAndTitle();
        return;
    }
    if ((key == Qt::Key_0 && mods == Qt::ControlModifier)) {
        lumaview_set_zoom_100(m_handle);
        m_viewport->update();
        updateStatusAndTitle();
        return;
    }
    if (key == Qt::Key_0 || key == Qt::Key_F) {
        lumaview_set_zoom_fit(m_handle);
        m_viewport->update();
        updateStatusAndTitle();
        return;
    }
    if (key == Qt::Key_Right || key == Qt::Key_PageDown || key == Qt::Key_Space) {
        lumaview_next_image(m_handle);
        m_viewport->update();
        updateStatusAndTitle();
        return;
    }
    if (key == Qt::Key_Left || key == Qt::Key_PageUp) {
        lumaview_prev_image(m_handle);
        m_viewport->update();
        updateStatusAndTitle();
        return;
    }
    if (key == Qt::Key_Home) {
        lumaview_first_image(m_handle);
        m_viewport->update();
        updateStatusAndTitle();
        return;
    }
    if (key == Qt::Key_End) {
        lumaview_last_image(m_handle);
        m_viewport->update();
        updateStatusAndTitle();
        return;
    }
}

void MainWindow::dragEnterEvent(QDragEnterEvent* event) {
    if (event->mimeData()->hasUrls()) {
        event->acceptProposedAction();
    }
}

void MainWindow::dropEvent(QDropEvent* event) {
    if (openDropped(event->mimeData()->urls())) {
        event->acceptProposedAction();
    }
}

void MainWindow::saveSnapshot(const QString& dir) {
    // The viewport is a native window that grab() leaves out: its container is filled with a
    // marker colour for the grab, and the viewport frame is drawn where the marker shows.
    const QColor marker(255, 0, 254);
    QPalette pal = m_viewportContainer->palette();
    pal.setColor(QPalette::Window, marker);
    m_viewportContainer->setPalette(pal);
    m_viewportContainer->setAutoFillBackground(true);
    QImage window = grab().toImage().convertToFormat(QImage::Format_RGB32);
    window.setDevicePixelRatio(1.0);
    m_viewportContainer->setAutoFillBackground(false);
    QRect area;
    for (int y = 0; y < window.height(); ++y) {
        const auto* line = reinterpret_cast<const QRgb*>(window.constScanLine(y));
        for (int x = 0; x < window.width(); ++x) {
            if (line[x] == marker.rgb()) {
                area = area.united(QRect(x, y, 1, 1));
            }
        }
    }
    const QString windowPath = dir + QStringLiteral("/window.png");
    if (area.isEmpty()) {
        window.save(windowPath);
        return;
    }
    connect(
        m_viewport, &ViewportWindow::snapshotSaved, this,
        [window, area, windowPath](const QString& viewportPath) mutable {
            QImage frame(viewportPath);
            frame.setDevicePixelRatio(1.0);
            QPainter p(&window);
            p.drawImage(area, frame);
            p.end();
            window.save(windowPath);
        },
        Qt::SingleShotConnection);
    m_viewport->requestSnapshot(dir + QStringLiteral("/viewport.png"));
}

bool MainWindow::openDropped(const QList<QUrl>& urls) {
    // The first local file or folder: an image is shown (its folder feeds the filmstrip and
    // the tile grid), a folder opens as tile grid.
    for (const QUrl& url : urls) {
        if (!url.isLocalFile()) {
            continue;
        }
        const QString path = url.toLocalFile();
        openPath(path);
        if (QFileInfo(path).isFile() && lumaview_get_view_mode(m_handle) == LUMAVIEW_VIEW_TILE_GRID) {
            setViewMode(m_lastImageViewMode);
        }
        activateWindow();
        return true;
    }
    return false;
}

void MainWindow::closeEvent(QCloseEvent* event) {
    m_settings.windowGeometry = saveGeometry();
    m_settings.save();
    KXmlGuiWindow::closeEvent(event);
}

} // namespace lumaview
