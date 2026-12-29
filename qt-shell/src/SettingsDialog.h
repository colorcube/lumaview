#pragma once

#include "AppSettings.h"

#include <QDialog>
#include <QList>
#include <QPair>

class QCheckBox;
class QComboBox;
class QPushButton;
class QSlider;
class QLabel;

namespace lumaview {

class SettingsDialog : public QDialog {
    Q_OBJECT
public:
    SettingsDialog(const AppSettings& current,
                   const QList<QPair<QString, QString>>& availableThemes,
                   QWidget* parent = nullptr);

    AppSettings resultSettings() const { return m_settings; }

signals:
    void clearCacheRequested();

private:
    void updateColorSwatch();

    AppSettings m_settings;
    QComboBox* m_themeCombo = nullptr;
    QComboBox* m_bgModeCombo = nullptr;
    QPushButton* m_customColorBtn = nullptr;
    QComboBox* m_defaultViewCombo = nullptr;
    QSlider* m_tileSizeSlider = nullptr;
    QLabel* m_tileSizeLabel = nullptr;
    QCheckBox* m_upscaleCheck = nullptr;
};

} // namespace lumaview
