#pragma once

#include "lumaview_ffi.h"

#include <QColor>
#include <QColorSpace>
#include <QHash>
#include <QImage>
#include <QOpenGLFunctions_3_3_Core>
#include <QOpenGLWindow>
#include <QPointF>
#include <QUrl>
#include <cstdint>

namespace lumaview {

class ViewportWindow : public QOpenGLWindow, protected QOpenGLFunctions_3_3_Core {
    Q_OBJECT
public:
    explicit ViewportWindow(LumaViewHandle* handle, const QColorSpace& requestedSpace,
                            QWindow* parent = nullptr);
    ~ViewportWindow() override;

    void setCanvasBackground(const QColor& color);
    void setTextColor(const QColor& color);
    void setAccentColor(const QColor& color);
    void setUiColors(const QColor& surfaceBg, const QColor& panelBg, const QColor& border);
    void syncActiveTexture();
    void clearThumbnailTextures();
    void setEmptyMessage(const QString& text);
    /// Saves the next frame as sRGB PNG (developer aid for screenshots); snapshotSaved() follows.
    void requestSnapshot(const QString& path);

    int glRedBits() const { return m_glRedBits; }
    bool is16BitTextureActive() const { return m_hasMainTex; }
    QColorSpace appliedSurfaceColorSpace() const { return m_appliedSpace; }

signals:
    void keyPressed(QKeyEvent* event);
    /// Files or folders dropped onto the viewport (a native window: drops never reach the
    /// main window on their own).
    void urlsDropped(const QList<QUrl>& urls);
    void snapshotSaved(const QString& path);
    void viewStateChanged();
    void toggleFullscreenRequested();
    void colorSpaceChangedOnSurface(const QColorSpace& effectiveSpace);
    void tileSizeWheelChanged(float newSizeLogical);
    void tileGridRequested();
    void imageViewRequested();

protected:
    bool event(QEvent* ev) override;
    void initializeGL() override;
    void resizeGL(int w, int h) override;
    void paintGL() override;

    void wheelEvent(QWheelEvent* event) override;
    void mousePressEvent(QMouseEvent* event) override;
    void mouseMoveEvent(QMouseEvent* event) override;
    void mouseReleaseEvent(QMouseEvent* event) override;
    void mouseDoubleClickEvent(QMouseEvent* event) override;
    void keyPressEvent(QKeyEvent* event) override;

private:
    struct CachedThumbTex {
        GLuint tex = 0;
        uint64_t gen = 0;
        int w = 0;
        int h = 0;
    };

    struct CachedLabelTex {
        GLuint tex = 0;
        int w = 0;
        int h = 0;
        QString text;
        bool selected = false;
    };

    bool compileShaders();
    void initQuadGeometry();
    void uploadMainTextureIfNeeded();
    GLuint ensureThumbnailTexture(size_t index);
    const CachedLabelTex& ensureLabelTexture(size_t index, const QString& text, int maxWidthPx,
                                             bool selected);
    const CachedLabelTex& ensureEmptyLabelTexture(int maxWidthPx);
    void drawColorQuad(float x, float y, float w, float h, const QColor& color);
    void drawTexturedQuad(GLuint tex, float x, float y, float w, float h, int mode,
                          float texW = 1.0f, float texH = 1.0f, float alpha = 1.0f);
    void renderSingleImage(float viewW, float viewH, bool clipToCanvas);
    void renderFilmstrip(float viewW, float viewH);
    void renderTileGrid(float viewW, float viewH);
    bool computeGridScrollbar(float viewW, float viewH, LumaViewRectF* outTrack,
                              LumaViewRectF* outThumb, float* outMaxScroll) const;
    void releaseGlResources();

    LumaViewHandle* m_handle = nullptr;
    QColorSpace m_appliedSpace;
    QColor m_canvasBg = QColor(0x19, 0x19, 0x19);
    QColor m_panelBg = QColor(0x20, 0x22, 0x26);
    QColor m_borderColor = QColor(0x3a, 0x3f, 0x47);
    QColor m_textColor = QColor(0xe6, 0xe8, 0xec);
    QColor m_accentColor = QColor(0x3d, 0xae, 0xe9);
    QString m_emptyMessage;

    bool m_glInitialized = false;
    int m_glRedBits = 8;
    GLuint m_program = 0;
    GLuint m_vao = 0;
    GLuint m_vbo = 0;

    GLint m_uViewport = -1;
    GLint m_uRect = -1;
    GLint m_uMode = -1;
    GLint m_uColor = -1;
    GLint m_uTex = -1;
    GLint m_uTexSize = -1;
    GLint m_uAlpha = -1;
    GLint m_uBgColor = -1;
    GLint m_uDpr = -1;

    GLuint m_mainTex = 0;
    uint64_t m_mainTexGen = 0;
    bool m_hasMainTex = false;
    QString m_snapshotPath;
    bool m_mainTexHasAlpha = false;
    uint32_t m_mainTexW = 0;
    uint32_t m_mainTexH = 0;

    QHash<size_t, CachedThumbTex> m_thumbTexCache;
    QHash<size_t, CachedLabelTex> m_labelTexCache;
    CachedLabelTex m_emptyLabelTex;

    bool m_panning = false;
    bool m_scrollingStrip = false;
    bool m_scrollingGrid = false;
    bool m_stripPendingClick = false;
    bool m_draggingStripScrollbar = false;
    bool m_draggingGridScrollbar = false;
    bool m_hoverStripScrollbar = false;
    bool m_hoverGridScrollbar = false;
    float m_scrollbarGrabOffsetPx = 0.0f;
    QPointF m_stripPressPosPx;
    QPointF m_lastMousePx;
};

} // namespace lumaview
