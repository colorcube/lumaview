#include "SettingsDialog.h"

#include <KLocalizedString>

#include <QCheckBox>
#include <QColorDialog>
#include <QComboBox>
#include <QDialogButtonBox>
#include <QFormLayout>
#include <QGroupBox>
#include <QHBoxLayout>
#include <QLabel>
#include <QPushButton>
#include <QSizePolicy>
#include <QSlider>
#include <QVBoxLayout>
#include <algorithm>

namespace lumaview {

SettingsDialog::SettingsDialog(const AppSettings& current,
                               const QList<QPair<QString, QString>>& availableThemes,
                               QWidget* parent)
    : QDialog(parent), m_settings(current) {
    setWindowTitle(i18n("Configure LumaView"));
    setMinimumWidth(540);

    const int ctrlH = std::max(32, fontMetrics().height() + 14);
    auto configureForm = [](QFormLayout* form) {
        form->setContentsMargins(16, 14, 16, 16);
        form->setHorizontalSpacing(16);
        form->setVerticalSpacing(12);
        form->setFieldGrowthPolicy(QFormLayout::ExpandingFieldsGrow);
        form->setRowWrapPolicy(QFormLayout::DontWrapRows);
        form->setLabelAlignment(Qt::AlignRight | Qt::AlignVCenter);
        form->setFormAlignment(Qt::AlignLeft | Qt::AlignTop);
    };

    auto* mainLayout = new QVBoxLayout(this);
    mainLayout->setContentsMargins(16, 16, 16, 16);
    mainLayout->setSpacing(14);

    // Appearance group
    auto* lookGroup = new QGroupBox(i18n("Appearance"), this);
    auto* lookForm = new QFormLayout(lookGroup);
    configureForm(lookForm);

    m_themeCombo = new QComboBox(lookGroup);
    m_themeCombo->setMinimumHeight(ctrlH);
    for (const auto& entry : availableThemes) {
        m_themeCombo->addItem(entry.second, entry.first);
    }
    const int themeIdx = m_themeCombo->findData(m_settings.themeId);
    if (themeIdx >= 0) {
        m_themeCombo->setCurrentIndex(themeIdx);
    }
    lookForm->addRow(i18n("Theme:"), m_themeCombo);

    m_bgModeCombo = new QComboBox(lookGroup);
    m_bgModeCombo->setMinimumHeight(ctrlH);
    m_bgModeCombo->addItem(i18n("Follow Theme"), static_cast<int>(BackgroundMode::FollowTheme));
    m_bgModeCombo->addItem(i18n("Studio Dark Gray (#191919)"),
                           static_cast<int>(BackgroundMode::StudioDark));
    m_bgModeCombo->addItem(i18n("Medium Dark Gray (#282828)"),
                           static_cast<int>(BackgroundMode::MediumDark));
    m_bgModeCombo->addItem(i18n("Neutral Gray 50% (#777777)"),
                           static_cast<int>(BackgroundMode::NeutralGray));
    m_bgModeCombo->addItem(i18n("Pure Black (#000000)"),
                           static_cast<int>(BackgroundMode::PureBlack));
    m_bgModeCombo->addItem(i18n("Pure White (#FFFFFF)"),
                           static_cast<int>(BackgroundMode::PureWhite));
    m_bgModeCombo->addItem(i18n("Custom Color"), static_cast<int>(BackgroundMode::Custom));
    const int bgIdx = m_bgModeCombo->findData(static_cast<int>(m_settings.backgroundMode));
    if (bgIdx >= 0) {
        m_bgModeCombo->setCurrentIndex(bgIdx);
    }

    auto* bgRow = new QHBoxLayout();
    bgRow->setContentsMargins(0, 0, 0, 0);
    bgRow->setSpacing(10);
    bgRow->addWidget(m_bgModeCombo, 1);
    m_customColorBtn = new QPushButton(lookGroup);
    m_customColorBtn->setFixedWidth(96);
    m_customColorBtn->setMinimumHeight(ctrlH);
    bgRow->addWidget(m_customColorBtn);
    lookForm->addRow(i18n("Canvas Background:"), bgRow);

    mainLayout->addWidget(lookGroup);

    // View group
    auto* viewGroup = new QGroupBox(i18n("Viewing"), this);
    auto* viewForm = new QFormLayout(viewGroup);
    configureForm(viewForm);

    m_defaultViewCombo = new QComboBox(viewGroup);
    m_defaultViewCombo->setMinimumHeight(ctrlH);
    m_defaultViewCombo->addItem(i18n("Single Image"), 0);
    m_defaultViewCombo->addItem(i18n("Single Image and Filmstrip"), 1);
    m_defaultViewCombo->addItem(i18n("Folder as Tile Grid"), 2);
    m_defaultViewCombo->setCurrentIndex(m_settings.defaultViewMode);
    viewForm->addRow(i18n("Startup View Mode:"), m_defaultViewCombo);

    auto* tileRow = new QHBoxLayout();
    tileRow->setContentsMargins(0, 0, 0, 0);
    tileRow->setSpacing(12);
    m_tileSizeSlider = new QSlider(Qt::Horizontal, viewGroup);
    m_tileSizeSlider->setRange(120, 360);
    m_tileSizeSlider->setValue(static_cast<int>(m_settings.tileSizeLogical));
    m_tileSizeSlider->setMinimumHeight(ctrlH);
    m_tileSizeLabel = new QLabel(QString::number(m_tileSizeSlider->value()) + QStringLiteral(" px"),
                                 viewGroup);
    m_tileSizeLabel->setMinimumWidth(52);
    m_tileSizeLabel->setMinimumHeight(ctrlH);
    tileRow->addWidget(m_tileSizeSlider, 1);
    tileRow->addWidget(m_tileSizeLabel);
    viewForm->addRow(i18n("Default Tile Size:"), tileRow);

    m_upscaleCheck = new QCheckBox(i18n("Enlarge small images to fit window"), viewGroup);
    m_upscaleCheck->setChecked(m_settings.upscaleSmallImages);
    m_upscaleCheck->setMinimumHeight(ctrlH);
    viewForm->addRow(QString(), m_upscaleCheck);

    auto* clearCacheBtn = new QPushButton(i18n("Clear Thumbnail Cache"), viewGroup);
    clearCacheBtn->setMinimumHeight(ctrlH);
    clearCacheBtn->setMinimumWidth(180);
    clearCacheBtn->setSizePolicy(QSizePolicy::Maximum, QSizePolicy::Fixed);
    viewForm->addRow(i18n("Cache:"), clearCacheBtn);

    mainLayout->addWidget(viewGroup);

    auto* noteLabel = new QLabel(
        i18n("Note: Monitor color profiles are handled automatically by KWin via Wayland "
             "wp_color_manager_v1. LumaView transforms embedded image profiles in 16-bit precision "
             "via liblcms2 before handing them to KWin."),
        this);
    noteLabel->setWordWrap(true);
    noteLabel->setEnabled(false);
    mainLayout->addWidget(noteLabel);

    auto* buttons = new QDialogButtonBox(QDialogButtonBox::Ok | QDialogButtonBox::Cancel, this);
    mainLayout->addWidget(buttons);

    updateColorSwatch();

    connect(m_bgModeCombo, &QComboBox::currentIndexChanged, this, [this]() {
        m_settings.backgroundMode =
            static_cast<BackgroundMode>(m_bgModeCombo->currentData().toInt());
        updateColorSwatch();
    });
    connect(m_customColorBtn, &QPushButton::clicked, this, [this]() {
        const QColor chosen =
            QColorDialog::getColor(m_settings.customBackgroundColor, this,
                                   i18n("Choose Background Color"));
        if (chosen.isValid()) {
            m_settings.customBackgroundColor = chosen;
            m_settings.backgroundMode = BackgroundMode::Custom;
            const int idx = m_bgModeCombo->findData(static_cast<int>(BackgroundMode::Custom));
            if (idx >= 0) {
                m_bgModeCombo->setCurrentIndex(idx);
            }
            updateColorSwatch();
        }
    });
    connect(m_tileSizeSlider, &QSlider::valueChanged, this, [this](int val) {
        m_tileSizeLabel->setText(QString::number(val) + QStringLiteral(" px"));
    });
    connect(clearCacheBtn, &QPushButton::clicked, this, [this, clearCacheBtn]() {
        emit clearCacheRequested();
        clearCacheBtn->setText(i18n("Cache Cleared"));
        clearCacheBtn->setEnabled(false);
    });
    connect(buttons, &QDialogButtonBox::accepted, this, [this]() {
        m_settings.themeId = m_themeCombo->currentData().toString();
        m_settings.backgroundMode =
            static_cast<BackgroundMode>(m_bgModeCombo->currentData().toInt());
        m_settings.defaultViewMode =
            static_cast<uint8_t>(m_defaultViewCombo->currentData().toUInt());
        m_settings.tileSizeLogical = static_cast<float>(m_tileSizeSlider->value());
        m_settings.upscaleSmallImages = m_upscaleCheck->isChecked();
        accept();
    });
    connect(buttons, &QDialogButtonBox::rejected, this, &QDialog::reject);
    adjustSize();
}

void SettingsDialog::updateColorSwatch() {
    const QColor c = m_settings.effectiveBackgroundColor(palette());
    const bool isDark = c.lightness() < 128;
    m_customColorBtn->setText(c.name(QColor::HexRgb).toUpper());
    m_customColorBtn->setStyleSheet(
        QStringLiteral("QPushButton { background-color: %1; color: %2; border: 1px solid #666; "
                       "padding: 3px 6px; border-radius: 3px; }")
            .arg(c.name(QColor::HexRgb),
                 isDark ? QStringLiteral("#FFFFFF") : QStringLiteral("#000000")));
}

} // namespace lumaview
