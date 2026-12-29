#include "ViewportWindow.h"

#include <QDropEvent>
#include <QFont>
#include <QMimeData>
#include <QFontMetrics>
#include <QGuiApplication>
#include <QKeyEvent>
#include <QMouseEvent>
#include <QOpenGLContext>
#include <QPainter>
#include <QSurfaceFormat>
#include <QWheelEvent>

#include <algorithm>
#include <utility>
#include <cmath>
#include <vector>

namespace lumaview {

namespace {

const char* kVertexShaderSrc = R"glsl(
#version 330 core
layout(location = 0) in vec2 aPos;
layout(location = 1) in vec2 aUv;

uniform vec2 uViewport;
uniform vec4 uRect; // x, y, w, h in top-left physical pixels

out vec2 vUv;

void main() {
    vec2 px = uRect.xy + aPos * uRect.zw;
    vec2 ndc = vec2((px.x / uViewport.x) * 2.0 - 1.0,
                    1.0 - (px.y / uViewport.y) * 2.0);
    gl_Position = vec4(ndc, 0.0, 1.0);
    vUv = aUv;
}
)glsl";

// uMode:
//  0 = solid color rectangle
//  1 = 16-bit/8-bit RGBA image (with optional subtle checkerboard behind alpha)
//  2 = straight-alpha image/label blended over current destination
//  3 = crisp zoomed pixel-grid sampling (>= 200% zoom)
const char* kFragmentShaderSrc = R"glsl(
#version 330 core
in vec2 vUv;
out vec4 fragColor;

uniform int uMode;
uniform vec4 uColor;
uniform vec4 uBgColor;
uniform sampler2D uTex;
uniform vec2 uTexSize;
uniform float uAlpha;
uniform float uDpr;

vec4 sampleCrisp(vec2 uv) {
    vec2 texel = uv * uTexSize;
    vec2 f = fract(texel);
    vec2 seam = fwidth(texel);
    vec2 clamped = clamp((f - 0.5) / max(seam, vec2(0.0001)) + 0.5, 0.0, 1.0);
    vec2 sharpUv = (floor(texel) + clamped) / uTexSize;
    return texture(uTex, sharpUv);
}

void main() {
    if (uMode == 0) {
        fragColor = uColor;
        return;
    }
    vec4 s = (uMode == 3) ? sampleCrisp(vUv) : texture(uTex, vUv);
    if (uMode == 1) {
        // Blend transparent pixels over a subtle checkerboard tinted around background luminance.
        float lum = dot(uBgColor.rgb, vec3(0.299, 0.587, 0.114));
        float tile = max(8.0 * uDpr, 4.0);
        vec2 cell = floor(gl_FragCoord.xy / tile);
        float checker = mod(cell.x + cell.y, 2.0);
        vec3 baseA = uBgColor.rgb;
        vec3 baseB = (lum > 0.5) ? (uBgColor.rgb * 0.90) : (uBgColor.rgb + vec3(0.09));
        vec3 bg = mix(baseA, baseB, checker);
        fragColor = vec4(mix(bg, s.rgb, s.a), 1.0);
        return;
    }
    fragColor = vec4(s.rgb, s.a * uAlpha);
}
)glsl";

QString readEntryFilename(const LumaViewHandle* h, size_t idx) {
    std::vector<char> buf(512, '\0');
    const size_t needed = lumaview_get_entry_filename(h, idx, buf.data(), buf.size());
    if (needed >= buf.size()) {
        buf.resize(needed + 1, '\0');
        lumaview_get_entry_filename(h, idx, buf.data(), buf.size());
    }
    return QString::fromUtf8(buf.data());
}

} // namespace

ViewportWindow::ViewportWindow(LumaViewHandle* handle, const QColorSpace& requestedSpace,
                               QWindow* parent)
    : QOpenGLWindow(NoPartialUpdate, parent), m_handle(handle), m_appliedSpace(requestedSpace) {
    QSurfaceFormat fmt;
    fmt.setVersion(3, 3);
    fmt.setProfile(QSurfaceFormat::CoreProfile);
    fmt.setRedBufferSize(10);
    fmt.setGreenBufferSize(10);
    fmt.setBlueBufferSize(10);
    fmt.setAlphaBufferSize(2);
    fmt.setDepthBufferSize(0);
    fmt.setStencilBufferSize(0);
    fmt.setSwapBehavior(QSurfaceFormat::DoubleBuffer);
    fmt.setColorSpace(requestedSpace);
    setFormat(fmt);

    setCursor(Qt::ArrowCursor);
    connect(this, &QWindow::screenChanged, this, [this](QScreen*) { update(); });
}

bool ViewportWindow::event(QEvent* ev) {
    switch (ev ? ev->type() : QEvent::None) {
    case QEvent::DragEnter:
    case QEvent::DragMove: {
        auto* de = static_cast<QDropEvent*>(ev);
        if (de->mimeData()->hasUrls()) {
            de->acceptProposedAction();
        } else {
            de->ignore();
        }
        return true;
    }
    case QEvent::Drop: {
        auto* de = static_cast<QDropEvent*>(ev);
        if (de->mimeData()->hasUrls()) {
            de->acceptProposedAction();
            emit urlsDropped(de->mimeData()->urls());
        }
        return true;
    }
    default:
        break;
    }
    if (ev && (ev->type() == QEvent::DevicePixelRatioChange || ev->type() == QEvent::Expose)) {
        if (m_handle) {
            const qreal dpr = devicePixelRatio();
            const float pw = static_cast<float>(std::max<long>(1, std::lround(width() * dpr)));
            const float ph = static_cast<float>(std::max<long>(1, std::lround(height() * dpr)));
            lumaview_set_viewport(m_handle, pw, ph, static_cast<float>(dpr));
        }
        update();
    }
    return QOpenGLWindow::event(ev);
}

ViewportWindow::~ViewportWindow() {
    m_handle = nullptr;
    if (context() && isValid() && handle()) {
        makeCurrent();
        releaseGlResources();
        doneCurrent();
    }
}

void ViewportWindow::setCanvasBackground(const QColor& color) {
    m_canvasBg = color;
    update();
}

void ViewportWindow::setTextColor(const QColor& color) {
    if (m_textColor == color)
        return;
    m_textColor = color;
    if (context() && isValid()) {
        makeCurrent();
        for (auto& l : m_labelTexCache) {
            if (l.tex != 0)
                glDeleteTextures(1, &l.tex);
        }
        m_labelTexCache.clear();
        if (m_emptyLabelTex.tex != 0) {
            glDeleteTextures(1, &m_emptyLabelTex.tex);
            m_emptyLabelTex = {};
        }
        doneCurrent();
    }
    update();
}

void ViewportWindow::setAccentColor(const QColor& color) {
    m_accentColor = color;
    update();
}

void ViewportWindow::setUiColors(const QColor& surfaceBg, const QColor& panelBg,
                                 const QColor& border) {
    m_canvasBg = surfaceBg;
    m_panelBg = panelBg;
    m_borderColor = border;
    update();
}

void ViewportWindow::setEmptyMessage(const QString& text) {
    if (m_emptyMessage == text)
        return;
    m_emptyMessage = text;
    if (context() && isValid() && m_emptyLabelTex.tex != 0) {
        makeCurrent();
        glDeleteTextures(1, &m_emptyLabelTex.tex);
        m_emptyLabelTex = {};
        doneCurrent();
    }
    update();
}

void ViewportWindow::syncActiveTexture() {
    update();
}

void ViewportWindow::clearThumbnailTextures() {
    if (context() && isValid()) {
        makeCurrent();
        for (auto& t : m_thumbTexCache) {
            if (t.tex != 0)
                glDeleteTextures(1, &t.tex);
        }
        m_thumbTexCache.clear();
        for (auto& l : m_labelTexCache) {
            if (l.tex != 0)
                glDeleteTextures(1, &l.tex);
        }
        m_labelTexCache.clear();
        doneCurrent();
    }
    update();
}

void ViewportWindow::releaseGlResources() {
    if (!m_glInitialized)
        return;
    if (m_mainTex != 0) {
        glDeleteTextures(1, &m_mainTex);
        m_mainTex = 0;
    }
    for (auto& t : m_thumbTexCache) {
        if (t.tex != 0)
            glDeleteTextures(1, &t.tex);
    }
    m_thumbTexCache.clear();
    for (auto& l : m_labelTexCache) {
        if (l.tex != 0)
            glDeleteTextures(1, &l.tex);
    }
    m_labelTexCache.clear();
    if (m_emptyLabelTex.tex != 0) {
        glDeleteTextures(1, &m_emptyLabelTex.tex);
        m_emptyLabelTex = {};
    }
    if (m_vbo != 0) {
        glDeleteBuffers(1, &m_vbo);
        m_vbo = 0;
    }
    if (m_vao != 0) {
        glDeleteVertexArrays(1, &m_vao);
        m_vao = 0;
    }
    if (m_program != 0) {
        glDeleteProgram(m_program);
        m_program = 0;
    }
    m_glInitialized = false;
}

bool ViewportWindow::compileShaders() {
    auto compile = [this](GLenum type, const char* src) -> GLuint {
        GLuint sh = glCreateShader(type);
        glShaderSource(sh, 1, &src, nullptr);
        glCompileShader(sh);
        GLint ok = 0;
        glGetShaderiv(sh, GL_COMPILE_STATUS, &ok);
        if (!ok) {
            glDeleteShader(sh);
            return 0;
        }
        return sh;
    };

    const GLuint vs = compile(GL_VERTEX_SHADER, kVertexShaderSrc);
    const GLuint fs = compile(GL_FRAGMENT_SHADER, kFragmentShaderSrc);
    if (!vs || !fs) {
        if (vs)
            glDeleteShader(vs);
        if (fs)
            glDeleteShader(fs);
        return false;
    }
    m_program = glCreateProgram();
    glAttachShader(m_program, vs);
    glAttachShader(m_program, fs);
    glLinkProgram(m_program);
    glDeleteShader(vs);
    glDeleteShader(fs);

    GLint linked = 0;
    glGetProgramiv(m_program, GL_LINK_STATUS, &linked);
    if (!linked) {
        glDeleteProgram(m_program);
        m_program = 0;
        return false;
    }
    m_uViewport = glGetUniformLocation(m_program, "uViewport");
    m_uRect = glGetUniformLocation(m_program, "uRect");
    m_uMode = glGetUniformLocation(m_program, "uMode");
    m_uColor = glGetUniformLocation(m_program, "uColor");
    m_uTex = glGetUniformLocation(m_program, "uTex");
    m_uTexSize = glGetUniformLocation(m_program, "uTexSize");
    m_uAlpha = glGetUniformLocation(m_program, "uAlpha");
    m_uBgColor = glGetUniformLocation(m_program, "uBgColor");
    m_uDpr = glGetUniformLocation(m_program, "uDpr");
    return true;
}

void ViewportWindow::initQuadGeometry() {
    static constexpr float kVerts[] = {
        // pos.x, pos.y, u, v
        0.0f, 0.0f, 0.0f, 0.0f,
        1.0f, 0.0f, 1.0f, 0.0f,
        1.0f, 1.0f, 1.0f, 1.0f,

        0.0f, 0.0f, 0.0f, 0.0f,
        1.0f, 1.0f, 1.0f, 1.0f,
        0.0f, 1.0f, 0.0f, 1.0f,
    };
    glGenVertexArrays(1, &m_vao);
    glBindVertexArray(m_vao);
    glGenBuffers(1, &m_vbo);
    glBindBuffer(GL_ARRAY_BUFFER, m_vbo);
    glBufferData(GL_ARRAY_BUFFER, sizeof(kVerts), kVerts, GL_STATIC_DRAW);
    glEnableVertexAttribArray(0);
    glVertexAttribPointer(0, 2, GL_FLOAT, GL_FALSE, 4 * sizeof(float), nullptr);
    glEnableVertexAttribArray(1);
    glVertexAttribPointer(1, 2, GL_FLOAT, GL_FALSE, 4 * sizeof(float),
                          reinterpret_cast<void*>(2 * sizeof(float)));
    glBindVertexArray(0);
}

void ViewportWindow::initializeGL() {
    initializeOpenGLFunctions();
    m_glInitialized = compileShaders();
    if (m_glInitialized) {
        initQuadGeometry();
    }
    glDisable(GL_DEPTH_TEST);
    glEnable(GL_BLEND);
    glBlendFunc(GL_SRC_ALPHA, GL_ONE_MINUS_SRC_ALPHA);

    if (context()) {
        m_glRedBits = context()->format().redBufferSize();
        m_appliedSpace = context()->format().colorSpace().isValid()
                             ? context()->format().colorSpace()
                             : m_appliedSpace;
        emit colorSpaceChangedOnSurface(m_appliedSpace);
    }

    const qreal dpr = devicePixelRatio();
    lumaview_set_viewport(m_handle, static_cast<float>(width() * dpr),
                          static_cast<float>(height() * dpr), static_cast<float>(dpr));
}

void ViewportWindow::resizeGL(int w, int h) {
    const qreal dpr = devicePixelRatio();
    const int pw = std::max(1, static_cast<int>(std::lround(w * dpr)));
    const int ph = std::max(1, static_cast<int>(std::lround(h * dpr)));
    glViewport(0, 0, pw, ph);
    lumaview_set_viewport(m_handle, static_cast<float>(pw), static_cast<float>(ph),
                          static_cast<float>(dpr));
}

void ViewportWindow::uploadMainTextureIfNeeded() {
    if (!m_handle)
        return;
    const LumaViewActiveImageView view = lumaview_get_active_image(m_handle);
    if (!view.valid || !view.rgba16_pixels) {
        m_hasMainTex = false;
        return;
    }
    if (m_mainTex != 0 && m_mainTexGen == view.texture_generation) {
        return;
    }
    const bool canReuse = (m_mainTex != 0 && m_mainTexW == view.width && m_mainTexH == view.height);
    if (m_mainTex == 0) {
        glGenTextures(1, &m_mainTex);
    }
    glBindTexture(GL_TEXTURE_2D, m_mainTex);
    glPixelStorei(GL_UNPACK_ALIGNMENT, 2);
    if (canReuse) {
        glTexSubImage2D(GL_TEXTURE_2D, 0, 0, 0, static_cast<GLsizei>(view.width),
                        static_cast<GLsizei>(view.height), GL_RGBA, GL_UNSIGNED_SHORT,
                        view.rgba16_pixels);
    } else {
        glTexParameteri(GL_TEXTURE_2D, GL_TEXTURE_WRAP_S, GL_CLAMP_TO_EDGE);
        glTexParameteri(GL_TEXTURE_2D, GL_TEXTURE_WRAP_T, GL_CLAMP_TO_EDGE);
        glTexParameteri(GL_TEXTURE_2D, GL_TEXTURE_MIN_FILTER, GL_LINEAR_MIPMAP_LINEAR);
        glTexParameteri(GL_TEXTURE_2D, GL_TEXTURE_MAG_FILTER, GL_LINEAR);
        glTexImage2D(GL_TEXTURE_2D, 0, GL_RGBA16, static_cast<GLsizei>(view.width),
                     static_cast<GLsizei>(view.height), 0, GL_RGBA, GL_UNSIGNED_SHORT,
                     view.rgba16_pixels);
    }
    glGenerateMipmap(GL_TEXTURE_2D);

    m_mainTexGen = view.texture_generation;
    m_mainTexW = view.width;
    m_mainTexH = view.height;
    m_mainTexHasAlpha = view.has_alpha;
    m_hasMainTex = true;
}

GLuint ViewportWindow::ensureThumbnailTexture(size_t index) {
    const LumaViewThumbnailView tv = lumaview_get_thumbnail(m_handle, index);
    if (!tv.valid || !tv.rgba8_pixels)
        return 0;

    auto it = m_thumbTexCache.find(index);
    if (it != m_thumbTexCache.end() && it->gen == tv.generation) {
        return it->tex;
    }
    GLuint tex = (it != m_thumbTexCache.end()) ? it->tex : 0;
    if (tex == 0) {
        glGenTextures(1, &tex);
    }
    glBindTexture(GL_TEXTURE_2D, tex);
    glPixelStorei(GL_UNPACK_ALIGNMENT, 1);
    glTexParameteri(GL_TEXTURE_2D, GL_TEXTURE_WRAP_S, GL_CLAMP_TO_EDGE);
    glTexParameteri(GL_TEXTURE_2D, GL_TEXTURE_WRAP_T, GL_CLAMP_TO_EDGE);
    glTexParameteri(GL_TEXTURE_2D, GL_TEXTURE_MIN_FILTER, GL_LINEAR);
    glTexParameteri(GL_TEXTURE_2D, GL_TEXTURE_MAG_FILTER, GL_LINEAR);
    glTexImage2D(GL_TEXTURE_2D, 0, GL_RGBA8, static_cast<GLsizei>(tv.width),
                 static_cast<GLsizei>(tv.height), 0, GL_RGBA, GL_UNSIGNED_BYTE, tv.rgba8_pixels);
    m_thumbTexCache.insert(index,
                           CachedThumbTex{tex, tv.generation, static_cast<int>(tv.width),
                                          static_cast<int>(tv.height)});
    return tex;
}

const ViewportWindow::CachedLabelTex& ViewportWindow::ensureLabelTexture(size_t index,
                                                                         const QString& text,
                                                                         int maxWidthPx,
                                                                         bool selected) {
    auto it = m_labelTexCache.find(index);
    if (it != m_labelTexCache.end() && it->text == text && it->w == maxWidthPx &&
        it->selected == selected) {
        return *it;
    }
    const qreal dpr = devicePixelRatio();
    const int labelH = std::max(18, static_cast<int>(std::lround(22.0 * dpr)));
    const int texW = std::max(16, maxWidthPx);
    QImage img(texW, labelH, QImage::Format_RGBA8888);
    img.fill(Qt::transparent);

    QPainter p(&img);
    QFont f = QGuiApplication::font();
    f.setPixelSize(std::max(10, static_cast<int>(std::lround(12.0 * dpr))));
    f.setBold(selected);
    p.setFont(f);
    p.setPen(selected ? m_accentColor.lighter(120) : m_textColor);
    const QFontMetrics fm(f);
    const QString elided = fm.elidedText(text, Qt::ElideMiddle, texW - 8);
    p.drawText(QRect(4, 0, texW - 8, labelH), Qt::AlignCenter | Qt::TextSingleLine, elided);
    p.end();

    GLuint tex = (it != m_labelTexCache.end()) ? it->tex : 0;
    if (tex == 0) {
        glGenTextures(1, &tex);
    }
    glBindTexture(GL_TEXTURE_2D, tex);
    glPixelStorei(GL_UNPACK_ALIGNMENT, 4);
    glTexParameteri(GL_TEXTURE_2D, GL_TEXTURE_WRAP_S, GL_CLAMP_TO_EDGE);
    glTexParameteri(GL_TEXTURE_2D, GL_TEXTURE_WRAP_T, GL_CLAMP_TO_EDGE);
    glTexParameteri(GL_TEXTURE_2D, GL_TEXTURE_MIN_FILTER, GL_LINEAR);
    glTexParameteri(GL_TEXTURE_2D, GL_TEXTURE_MAG_FILTER, GL_LINEAR);
    glTexImage2D(GL_TEXTURE_2D, 0, GL_RGBA8, img.width(), img.height(), 0, GL_RGBA,
                 GL_UNSIGNED_BYTE, img.constBits());
    auto inserted = m_labelTexCache.insert(
        index, CachedLabelTex{tex, texW, labelH, text, selected});
    return *inserted;
}

const ViewportWindow::CachedLabelTex& ViewportWindow::ensureEmptyLabelTexture(int maxWidthPx) {
    if (m_emptyLabelTex.tex != 0 && m_emptyLabelTex.text == m_emptyMessage &&
        m_emptyLabelTex.w == maxWidthPx) {
        return m_emptyLabelTex;
    }
    const qreal dpr = devicePixelRatio();
    const int texW = std::clamp(maxWidthPx, 200, 900);
    const int texH = std::max(80, static_cast<int>(std::lround(110.0 * dpr)));
    QImage img(texW, texH, QImage::Format_RGBA8888);
    img.fill(Qt::transparent);

    QPainter p(&img);
    QFont f = QGuiApplication::font();
    f.setPixelSize(std::max(13, static_cast<int>(std::lround(15.0 * dpr))));
    p.setFont(f);
    QColor muted = m_textColor;
    muted.setAlpha(180);
    p.setPen(muted);
    p.drawText(QRect(12, 8, texW - 24, texH - 16), Qt::AlignCenter | Qt::TextWordWrap,
               m_emptyMessage);
    p.end();

    if (m_emptyLabelTex.tex == 0) {
        glGenTextures(1, &m_emptyLabelTex.tex);
    }
    glBindTexture(GL_TEXTURE_2D, m_emptyLabelTex.tex);
    glPixelStorei(GL_UNPACK_ALIGNMENT, 4);
    glTexParameteri(GL_TEXTURE_2D, GL_TEXTURE_WRAP_S, GL_CLAMP_TO_EDGE);
    glTexParameteri(GL_TEXTURE_2D, GL_TEXTURE_WRAP_T, GL_CLAMP_TO_EDGE);
    glTexParameteri(GL_TEXTURE_2D, GL_TEXTURE_MIN_FILTER, GL_LINEAR);
    glTexParameteri(GL_TEXTURE_2D, GL_TEXTURE_MAG_FILTER, GL_LINEAR);
    glTexImage2D(GL_TEXTURE_2D, 0, GL_RGBA8, img.width(), img.height(), 0, GL_RGBA,
                 GL_UNSIGNED_BYTE, img.constBits());
    m_emptyLabelTex.w = texW;
    m_emptyLabelTex.h = texH;
    m_emptyLabelTex.text = m_emptyMessage;
    return m_emptyLabelTex;
}

void ViewportWindow::drawColorQuad(float x, float y, float w, float h, const QColor& color) {
    glUniform1i(m_uMode, 0);
    glUniform4f(m_uRect, x, y, w, h);
    glUniform4f(m_uColor, color.redF(), color.greenF(), color.blueF(), color.alphaF());
    glDrawArrays(GL_TRIANGLES, 0, 6);
}

void ViewportWindow::drawTexturedQuad(GLuint tex, float x, float y, float w, float h, int mode,
                                      float texW, float texH, float alpha) {
    glActiveTexture(GL_TEXTURE0);
    glBindTexture(GL_TEXTURE_2D, tex);
    glUniform1i(m_uTex, 0);
    glUniform1i(m_uMode, mode);
    glUniform4f(m_uRect, x, y, w, h);
    glUniform2f(m_uTexSize, std::max(1.0f, texW), std::max(1.0f, texH));
    glUniform1f(m_uAlpha, alpha);
    glDrawArrays(GL_TRIANGLES, 0, 6);
}

void ViewportWindow::paintGL() {
    if (!m_glInitialized || !m_handle)
        return;

    const qreal dpr = devicePixelRatio();
    const float viewW = static_cast<float>(std::max<long>(1, std::lround(width() * dpr)));
    const float viewH = static_cast<float>(std::max<long>(1, std::lround(height() * dpr)));
    lumaview_set_viewport(m_handle, viewW, viewH, static_cast<float>(dpr));

    glViewport(0, 0, static_cast<GLsizei>(viewW), static_cast<GLsizei>(viewH));
    glClearColor(m_canvasBg.redF(), m_canvasBg.greenF(), m_canvasBg.blueF(), 1.0f);
    glClear(GL_COLOR_BUFFER_BIT);

    glUseProgram(m_program);
    glBindVertexArray(m_vao);
    glUniform2f(m_uViewport, viewW, viewH);
    glUniform4f(m_uBgColor, m_canvasBg.redF(), m_canvasBg.greenF(), m_canvasBg.blueF(), 1.0f);
    glUniform1f(m_uDpr, static_cast<float>(dpr));

    const uint8_t mode = lumaview_get_view_mode(m_handle);
    if (mode == LUMAVIEW_VIEW_TILE_GRID) {
        renderTileGrid(viewW, viewH);
    } else if (mode == LUMAVIEW_VIEW_FILMSTRIP) {
        renderSingleImage(viewW, viewH, true);
        renderFilmstrip(viewW, viewH);
    } else {
        renderSingleImage(viewW, viewH, false);
    }

    glBindVertexArray(0);
    glUseProgram(0);

    if (!m_snapshotPath.isEmpty()) {
        // Read back before the buffer swap (the back buffer is undefined afterwards on Wayland)
        // and convert from the surface colour space to sRGB.
        const int w = static_cast<int>(viewW);
        const int h = static_cast<int>(viewH);
        QImage img(w, h, QImage::Format_RGBA8888);
        glPixelStorei(GL_PACK_ALIGNMENT, 1);
        glReadPixels(0, 0, w, h, GL_RGBA, GL_UNSIGNED_BYTE, img.bits());
#if QT_VERSION >= QT_VERSION_CHECK(6, 9, 0)
        img = img.flipped(Qt::Vertical).convertToFormat(QImage::Format_RGB32);
#else
        img = img.mirrored(false, true).convertToFormat(QImage::Format_RGB32);
#endif
        if (m_appliedSpace.isValid()) {
            img.setColorSpace(m_appliedSpace);
            img.convertToColorSpace(QColorSpace(QColorSpace::SRgb));
        }
        const QString path = std::exchange(m_snapshotPath, QString());
        img.save(path);
        emit snapshotSaved(path);
    }
}

void ViewportWindow::requestSnapshot(const QString& path) {
    m_snapshotPath = path;
    update();
}

void ViewportWindow::renderSingleImage(float viewW, float viewH, bool clipToCanvas) {
    uploadMainTextureIfNeeded();
    LumaViewRectF strip{};
    const bool hasStrip = clipToCanvas && lumaview_filmstrip_rect(m_handle, &strip);
    const float canvasH = hasStrip ? strip.y : viewH;

    if (!m_hasMainTex) {
        if (!m_emptyMessage.isEmpty()) {
            const auto& lbl = ensureEmptyLabelTexture(static_cast<int>(viewW * 0.65f));
            drawTexturedQuad(lbl.tex, (viewW - lbl.w) * 0.5f, (canvasH - lbl.h) * 0.5f,
                             static_cast<float>(lbl.w), static_cast<float>(lbl.h), 2);
        }
        return;
    }

    const LumaViewActiveImageView view = lumaview_get_active_image(m_handle);
    if (!view.valid)
        return;

    if (hasStrip) {
        glEnable(GL_SCISSOR_TEST);
        glScissor(0, static_cast<GLint>(std::lround(viewH - canvasH)),
                  static_cast<GLsizei>(std::lround(viewW)),
                  static_cast<GLsizei>(std::lround(canvasH)));
    }

    const int drawMode = (view.effective_zoom >= 2.0f) ? 3 : 1;
    drawTexturedQuad(m_mainTex, view.draw_rect.x, view.draw_rect.y, view.draw_rect.w,
                     view.draw_rect.h, drawMode, static_cast<float>(m_mainTexW),
                     static_cast<float>(m_mainTexH));

    if (hasStrip) {
        glDisable(GL_SCISSOR_TEST);
    }
}

void ViewportWindow::renderFilmstrip(float viewW, float viewH) {
    LumaViewRectF strip{};
    if (!lumaview_filmstrip_rect(m_handle, &strip))
        return;

    drawColorQuad(strip.x, strip.y, strip.w, strip.h, m_panelBg);
    drawColorQuad(strip.x, strip.y, strip.w, static_cast<float>(std::max(1.0, devicePixelRatio())),
                  m_borderColor);

    size_t first = 0;
    size_t last = 0;
    if (!lumaview_visible_filmstrip_range(m_handle, &first, &last))
        return;

    lumaview_request_visible_thumbnails(m_handle, first > 4 ? first - 4 : 0, last + 6);
    const LumaViewStatus status = lumaview_get_status(m_handle);
    const float borderPx = static_cast<float>(std::max(2.0, 2.0 * devicePixelRatio()));

    glEnable(GL_SCISSOR_TEST);
    glScissor(0, 0, static_cast<GLsizei>(std::lround(viewW)),
              static_cast<GLsizei>(std::lround(viewH - strip.y)));

    for (size_t idx = first; idx <= last; ++idx) {
        LumaViewRectF r{};
        if (!lumaview_filmstrip_item_rect(m_handle, idx, &r))
            continue;
        const bool isActive = (idx == status.current_index);
        if (isActive) {
            drawColorQuad(r.x - borderPx, r.y - borderPx, r.w + borderPx * 2.0f,
                          r.h + borderPx * 2.0f, m_accentColor);
        }
        drawColorQuad(r.x, r.y, r.w, r.h, m_canvasBg);

        const GLuint tex = ensureThumbnailTexture(idx);
        if (tex != 0) {
            const auto& info = m_thumbTexCache[idx];
            const float pad = 4.0f * static_cast<float>(devicePixelRatio());
            const float availW = std::max(1.0f, r.w - pad * 2.0f);
            const float availH = std::max(1.0f, r.h - pad * 2.0f);
            const float scale = std::min(availW / info.w, availH / info.h);
            const float dw = info.w * scale;
            const float dh = info.h * scale;
            drawTexturedQuad(tex, r.x + (r.w - dw) * 0.5f, r.y + (r.h - dh) * 0.5f, dw, dh, 1,
                             static_cast<float>(info.w), static_cast<float>(info.h));
        }
    }

    glDisable(GL_SCISSOR_TEST);

    // Interactive horizontal scrollbar at the bottom of the filmstrip.
    LumaViewFilmstripMetrics fm{};
    if (lumaview_filmstrip_metrics(m_handle, &fm) && fm.max_scroll_px > 0.5f &&
        fm.thumb_rect.w > 0.0f) {
        const float dpr = static_cast<float>(devicePixelRatio());
        const bool active = m_hoverStripScrollbar || m_draggingStripScrollbar;
        const float barH = (active ? 8.0f : 6.0f) * dpr;
        const float barY = fm.track_rect.y + (fm.track_rect.h - barH) * 0.5f;
        QColor trackColor = m_borderColor;
        trackColor.setAlpha(active ? 110 : 65);
        drawColorQuad(fm.track_rect.x, barY, fm.track_rect.w, barH, trackColor);

        QColor thumbColor = active ? m_accentColor : m_textColor;
        if (!active) {
            thumbColor.setAlpha(155);
        }
        drawColorQuad(fm.thumb_rect.x, barY, fm.thumb_rect.w, barH, thumbColor);
    }
}

bool ViewportWindow::computeGridScrollbar(float viewW, float viewH, LumaViewRectF* outTrack,
                                          LumaViewRectF* outThumb, float* outMaxScroll) const {
    if (!m_handle || !outTrack || !outThumb || !outMaxScroll)
        return false;
    const LumaViewTileGridMetrics m = lumaview_tile_grid_metrics(m_handle);
    if (m.max_scroll_px <= 0.5f || m.content_h_px <= viewH)
        return false;
    const float dpr = static_cast<float>(devicePixelRatio());
    const float hitW = 16.0f * dpr;
    const float padY = 6.0f * dpr;
    const float trackH = std::max(1.0f, viewH - padY * 2.0f);
    *outTrack = LumaViewRectF{viewW - hitW, padY, hitW, trackH};
    const float thumbH = std::clamp((viewH / m.content_h_px) * trackH,
                                    std::min(36.0f * dpr, trackH), trackH);
    const float ratio = std::clamp(m.scroll_px / m.max_scroll_px, 0.0f, 1.0f);
    const float thumbY = padY + ratio * (trackH - thumbH);
    *outThumb = LumaViewRectF{viewW - hitW, thumbY, hitW, thumbH};
    *outMaxScroll = m.max_scroll_px;
    return true;
}

void ViewportWindow::renderTileGrid(float viewW, float viewH) {
    const LumaViewStatus status = lumaview_get_status(m_handle);
    if (status.total_entries == 0) {
        if (!m_emptyMessage.isEmpty()) {
            const auto& lbl = ensureEmptyLabelTexture(static_cast<int>(viewW * 0.65f));
            drawTexturedQuad(lbl.tex, (viewW - lbl.w) * 0.5f, (viewH - lbl.h) * 0.5f,
                             static_cast<float>(lbl.w), static_cast<float>(lbl.h), 2);
        }
        return;
    }

    size_t first = 0;
    size_t last = 0;
    if (!lumaview_visible_tile_range(m_handle, &first, &last))
        return;
    lumaview_request_visible_thumbnails(m_handle, first > 6 ? first - 6 : 0, last + 12);

    const float dpr = static_cast<float>(devicePixelRatio());
    const float borderPx = std::max(2.0f, 2.0f * dpr);
    const LumaViewTileGridMetrics metrics = lumaview_tile_grid_metrics(m_handle);

    for (size_t idx = first; idx <= last; ++idx) {
        LumaViewRectF r{};
        if (!lumaview_tile_rect(m_handle, idx, &r))
            continue;
        if (r.y + metrics.cell_h_px < 0.0f || r.y > viewH)
            continue;

        const bool isActive = (idx == status.current_index);
        if (isActive) {
            drawColorQuad(r.x - borderPx, r.y - borderPx, r.w + borderPx * 2.0f,
                          metrics.cell_h_px + borderPx * 2.0f, m_accentColor);
        }
        drawColorQuad(r.x, r.y, r.w, metrics.cell_h_px, m_panelBg);

        const GLuint tex = ensureThumbnailTexture(idx);
        if (tex != 0) {
            const auto& info = m_thumbTexCache[idx];
            const float pad = 6.0f * dpr;
            const float availW = std::max(1.0f, r.w - pad * 2.0f);
            const float availH = std::max(1.0f, r.h - pad * 2.0f);
            const float scale = std::min(availW / info.w, availH / info.h);
            const float dw = info.w * scale;
            const float dh = info.h * scale;
            drawTexturedQuad(tex, r.x + (r.w - dw) * 0.5f, r.y + (r.h - dh) * 0.5f, dw, dh, 1,
                             static_cast<float>(info.w), static_cast<float>(info.h));
        }

        const QString name = readEntryFilename(m_handle, idx);
        const auto& lbl = ensureLabelTexture(idx, name, static_cast<int>(r.w), isActive);
        drawTexturedQuad(lbl.tex, r.x, r.y + r.h + (metrics.label_h_px - lbl.h) * 0.5f,
                         static_cast<float>(lbl.w), static_cast<float>(lbl.h), 2);
    }

    // Interactive vertical scrollbar when directory exceeds viewport height.
    LumaViewRectF track{};
    LumaViewRectF thumb{};
    float maxScroll = 0.0f;
    if (computeGridScrollbar(viewW, viewH, &track, &thumb, &maxScroll)) {
        const bool active = m_hoverGridScrollbar || m_draggingGridScrollbar;
        const float barW = (active ? 9.0f : 6.0f) * dpr;
        const float barX = viewW - barW - 4.0f * dpr;
        QColor trackColor = m_borderColor;
        trackColor.setAlpha(active ? 110 : 60);
        drawColorQuad(barX, track.y, barW, track.h, trackColor);

        QColor thumbColor = active ? m_accentColor : m_textColor;
        if (!active) {
            thumbColor.setAlpha(155);
        }
        drawColorQuad(barX, thumb.y, barW, thumb.h, thumbColor);
    }
}

void ViewportWindow::wheelEvent(QWheelEvent* event) {
    if (!m_handle)
        return;
    const qreal dpr = devicePixelRatio();
    const QPointF posPx = event->position() * dpr;
    const uint8_t mode = lumaview_get_view_mode(m_handle);

    const float steps = !event->angleDelta().isNull()
                            ? (event->angleDelta().y() / 120.0f)
                            : (event->pixelDelta().y() / 48.0f);

    if (mode == LUMAVIEW_VIEW_TILE_GRID) {
        if (event->modifiers() & Qt::ControlModifier) {
            const float cur = lumaview_get_tile_size_logical(m_handle);
            const float next = std::clamp(cur + steps * 20.0f, 120.0f, 360.0f);
            lumaview_set_tile_size_logical(m_handle, next);
            emit tileSizeWheelChanged(next);
        } else {
            const float scrollDelta = !event->pixelDelta().isNull()
                                          ? static_cast<float>(-event->pixelDelta().y() * dpr)
                                          : static_cast<float>(-steps * 96.0f * dpr);
            lumaview_scroll_grid(m_handle, scrollDelta);
        }
        update();
        event->accept();
        return;
    }

    if (mode == LUMAVIEW_VIEW_FILMSTRIP) {
        LumaViewRectF strip{};
        if (lumaview_filmstrip_rect(m_handle, &strip) && posPx.y() >= strip.y) {
            float horiz = 0.0f;
            if (!event->pixelDelta().isNull()) {
                const QPoint pd = event->pixelDelta();
                const int primary = (std::abs(pd.x()) >= std::abs(pd.y())) ? pd.x() : pd.y();
                horiz = static_cast<float>(-primary * dpr);
            } else if (!event->angleDelta().isNull()) {
                const QPoint ad = event->angleDelta();
                const int primary = (std::abs(ad.x()) >= std::abs(ad.y())) ? ad.x() : ad.y();
                horiz = static_cast<float>(-(primary / 120.0f) * 160.0f * dpr);
            }
            lumaview_scroll_filmstrip(m_handle, horiz);
            update();
            event->accept();
            return;
        }
    }

    if (std::abs(steps) > 0.001f) {
        lumaview_zoom_at_cursor(m_handle, steps, static_cast<float>(posPx.x()),
                                static_cast<float>(posPx.y()));
        emit viewStateChanged();
        update();
    }
    event->accept();
}

void ViewportWindow::mousePressEvent(QMouseEvent* event) {
    if (!m_handle)
        return;
    requestActivate();

    const qreal dpr = devicePixelRatio();
    const float viewW = static_cast<float>(std::max<long>(1, std::lround(width() * dpr)));
    const float viewH = static_cast<float>(std::max<long>(1, std::lround(height() * dpr)));
    const QPointF posPx = event->position() * dpr;
    const uint8_t mode = lumaview_get_view_mode(m_handle);

    // Right-click on the main image jumps to Tile Grid view.
    if (event->button() == Qt::RightButton) {
        const LumaViewStatus st = lumaview_get_status(m_handle);
        if (mode == LUMAVIEW_VIEW_SINGLE && (st.has_active_image || st.directory_scanned)) {
            emit tileGridRequested();
            return;
        }
        if (mode == LUMAVIEW_VIEW_FILMSTRIP) {
            LumaViewRectF strip{};
            if ((!lumaview_filmstrip_rect(m_handle, &strip) || posPx.y() < strip.y) &&
                (st.has_active_image || st.directory_scanned)) {
                emit tileGridRequested();
                return;
            }
        }
        return;
    }

    if (mode == LUMAVIEW_VIEW_TILE_GRID) {
        if (event->button() == Qt::LeftButton) {
            LumaViewRectF track{};
            LumaViewRectF thumb{};
            float maxScroll = 0.0f;
            if (computeGridScrollbar(viewW, viewH, &track, &thumb, &maxScroll) &&
                posPx.x() >= track.x - 2.0f * dpr) {
                if (posPx.y() >= thumb.y && posPx.y() <= thumb.y + thumb.h) {
                    m_draggingGridScrollbar = true;
                    m_scrollbarGrabOffsetPx = static_cast<float>(posPx.y()) - thumb.y;
                } else {
                    const float ratio = std::clamp(
                        (static_cast<float>(posPx.y()) - thumb.h * 0.5f - track.y) /
                            std::max(1.0f, track.h - thumb.h),
                        0.0f, 1.0f);
                    lumaview_set_grid_scroll(m_handle, ratio * maxScroll);
                    m_draggingGridScrollbar = true;
                    m_scrollbarGrabOffsetPx = thumb.h * 0.5f;
                }
                setCursor(Qt::ClosedHandCursor);
                update();
                return;
            }
            size_t idx = 0;
            if (lumaview_tile_hit_test(m_handle, static_cast<float>(posPx.x()),
                                       static_cast<float>(posPx.y()), &idx)) {
                lumaview_select_index(m_handle, idx);
                emit viewStateChanged();
                update();
            }
            return;
        }
        if (event->button() == Qt::MiddleButton) {
            m_scrollingGrid = true;
            m_lastMousePx = posPx;
            setCursor(Qt::ClosedHandCursor);
            return;
        }
        return;
    }

    if (mode == LUMAVIEW_VIEW_FILMSTRIP) {
        LumaViewRectF strip{};
        if (lumaview_filmstrip_rect(m_handle, &strip) && posPx.y() >= strip.y) {
            if (event->button() == Qt::MiddleButton) {
                m_scrollingStrip = true;
                m_lastMousePx = posPx;
                setCursor(Qt::ClosedHandCursor);
                return;
            }
            if (event->button() == Qt::LeftButton) {
                LumaViewFilmstripMetrics fm{};
                if (lumaview_filmstrip_metrics(m_handle, &fm) && fm.max_scroll_px > 0.5f &&
                    posPx.y() >= fm.track_rect.y - 2.0f * dpr) {
                    if (posPx.x() >= fm.thumb_rect.x &&
                        posPx.x() <= fm.thumb_rect.x + fm.thumb_rect.w) {
                        m_draggingStripScrollbar = true;
                        m_scrollbarGrabOffsetPx =
                            static_cast<float>(posPx.x()) - fm.thumb_rect.x;
                    } else {
                        const float ratio = std::clamp(
                            (static_cast<float>(posPx.x()) - fm.thumb_rect.w * 0.5f -
                             fm.track_rect.x) /
                                std::max(1.0f, fm.track_rect.w - fm.thumb_rect.w),
                            0.0f, 1.0f);
                        lumaview_set_filmstrip_scroll(m_handle, ratio * fm.max_scroll_px);
                        m_draggingStripScrollbar = true;
                        m_scrollbarGrabOffsetPx = fm.thumb_rect.w * 0.5f;
                    }
                    setCursor(Qt::ClosedHandCursor);
                    update();
                    return;
                }
                m_stripPendingClick = true;
                m_stripPressPosPx = posPx;
                m_lastMousePx = posPx;
                return;
            }
        }
    }

    if (event->button() == Qt::LeftButton || event->button() == Qt::MiddleButton) {
        m_panning = true;
        m_lastMousePx = posPx;
        setCursor(Qt::ClosedHandCursor);
    }
}

void ViewportWindow::mouseMoveEvent(QMouseEvent* event) {
    if (!m_handle)
        return;
    const qreal dpr = devicePixelRatio();
    const float viewW = static_cast<float>(std::max<long>(1, std::lround(width() * dpr)));
    const float viewH = static_cast<float>(std::max<long>(1, std::lround(height() * dpr)));
    const QPointF posPx = event->position() * dpr;

    if (m_draggingGridScrollbar) {
        LumaViewRectF track{};
        LumaViewRectF thumb{};
        float maxScroll = 0.0f;
        if (computeGridScrollbar(viewW, viewH, &track, &thumb, &maxScroll)) {
            const float newThumbY = static_cast<float>(posPx.y()) - m_scrollbarGrabOffsetPx;
            const float ratio =
                std::clamp((newThumbY - track.y) / std::max(1.0f, track.h - thumb.h), 0.0f, 1.0f);
            lumaview_set_grid_scroll(m_handle, ratio * maxScroll);
            update();
        }
        return;
    }

    if (m_draggingStripScrollbar) {
        LumaViewFilmstripMetrics fm{};
        if (lumaview_filmstrip_metrics(m_handle, &fm) && fm.max_scroll_px > 0.5f) {
            const float newThumbX = static_cast<float>(posPx.x()) - m_scrollbarGrabOffsetPx;
            const float ratio = std::clamp(
                (newThumbX - fm.track_rect.x) /
                    std::max(1.0f, fm.track_rect.w - fm.thumb_rect.w),
                0.0f, 1.0f);
            lumaview_set_filmstrip_scroll(m_handle, ratio * fm.max_scroll_px);
            update();
        }
        return;
    }

    if (m_stripPendingClick) {
        if (std::abs(posPx.x() - m_stripPressPosPx.x()) >= 10.0 * dpr) {
            m_stripPendingClick = false;
            m_scrollingStrip = true;
            setCursor(Qt::ClosedHandCursor);
        } else {
            return;
        }
    }

    if (m_scrollingStrip) {
        lumaview_scroll_filmstrip(m_handle, static_cast<float>(m_lastMousePx.x() - posPx.x()));
        m_lastMousePx = posPx;
        update();
        return;
    }

    if (m_scrollingGrid) {
        lumaview_scroll_grid(m_handle, static_cast<float>(m_lastMousePx.y() - posPx.y()));
        m_lastMousePx = posPx;
        update();
        return;
    }

    if (m_panning) {
        lumaview_pan_by(m_handle, static_cast<float>(posPx.x() - m_lastMousePx.x()),
                        static_cast<float>(posPx.y() - m_lastMousePx.y()));
        m_lastMousePx = posPx;
        emit viewStateChanged();
        update();
        return;
    }

    // Hover feedback for interactive scrollbars.
    const uint8_t mode = lumaview_get_view_mode(m_handle);
    bool newHoverGrid = false;
    bool newHoverStrip = false;
    if (mode == LUMAVIEW_VIEW_TILE_GRID) {
        LumaViewRectF track{};
        LumaViewRectF thumb{};
        float maxScroll = 0.0f;
        if (computeGridScrollbar(viewW, viewH, &track, &thumb, &maxScroll)) {
            newHoverGrid = (posPx.x() >= track.x - 2.0f * dpr);
        }
    } else if (mode == LUMAVIEW_VIEW_FILMSTRIP) {
        LumaViewFilmstripMetrics fm{};
        if (lumaview_filmstrip_metrics(m_handle, &fm) && fm.max_scroll_px > 0.5f) {
            newHoverStrip = (posPx.y() >= fm.track_rect.y - 2.0f * dpr);
        }
    }
    if (newHoverGrid != m_hoverGridScrollbar || newHoverStrip != m_hoverStripScrollbar) {
        m_hoverGridScrollbar = newHoverGrid;
        m_hoverStripScrollbar = newHoverStrip;
        setCursor((m_hoverGridScrollbar || m_hoverStripScrollbar) ? Qt::PointingHandCursor
                                                                  : Qt::ArrowCursor);
        update();
    }
}

void ViewportWindow::mouseReleaseEvent(QMouseEvent* event) {
    if (m_handle && m_stripPendingClick && event && event->button() == Qt::LeftButton) {
        const qreal dpr = devicePixelRatio();
        const QPointF posPx = event->position() * dpr;
        size_t idx = 0;
        const bool hit =
            lumaview_filmstrip_hit_test(m_handle, static_cast<float>(posPx.x()),
                                        static_cast<float>(posPx.y()), &idx) ||
            lumaview_filmstrip_hit_test(m_handle, static_cast<float>(m_stripPressPosPx.x()),
                                        static_cast<float>(m_stripPressPosPx.y()), &idx);
        if (hit) {
            lumaview_select_index(m_handle, idx);
            emit viewStateChanged();
        }
    }
    m_panning = false;
    m_scrollingStrip = false;
    m_scrollingGrid = false;
    m_stripPendingClick = false;
    m_draggingStripScrollbar = false;
    m_draggingGridScrollbar = false;
    setCursor((m_hoverGridScrollbar || m_hoverStripScrollbar) ? Qt::PointingHandCursor
                                                              : Qt::ArrowCursor);
    update();
}

void ViewportWindow::mouseDoubleClickEvent(QMouseEvent* event) {
    if (!m_handle || event->button() != Qt::LeftButton)
        return;
    const qreal dpr = devicePixelRatio();
    const float viewW = static_cast<float>(std::max<long>(1, std::lround(width() * dpr)));
    const float viewH = static_cast<float>(std::max<long>(1, std::lround(height() * dpr)));
    const QPointF posPx = event->position() * dpr;
    const uint8_t mode = lumaview_get_view_mode(m_handle);

    if (mode == LUMAVIEW_VIEW_TILE_GRID) {
        LumaViewRectF track{};
        LumaViewRectF thumb{};
        float maxScroll = 0.0f;
        if (computeGridScrollbar(viewW, viewH, &track, &thumb, &maxScroll) &&
            posPx.x() >= track.x - 2.0f * dpr) {
            return;
        }
        size_t idx = 0;
        if (lumaview_tile_hit_test(m_handle, static_cast<float>(posPx.x()),
                                   static_cast<float>(posPx.y()), &idx)) {
            lumaview_select_index(m_handle, idx);
            emit imageViewRequested();
        }
        return;
    }

    if (mode == LUMAVIEW_VIEW_FILMSTRIP) {
        LumaViewRectF strip{};
        if (lumaview_filmstrip_rect(m_handle, &strip) && posPx.y() >= strip.y) {
            LumaViewFilmstripMetrics fm{};
            const bool onScrollbar =
                lumaview_filmstrip_metrics(m_handle, &fm) && fm.max_scroll_px > 0.5f &&
                posPx.y() >= fm.track_rect.y - 2.0f * dpr;
            if (!onScrollbar) {
                size_t idx = 0;
                if (lumaview_filmstrip_hit_test(m_handle, static_cast<float>(posPx.x()),
                                                static_cast<float>(posPx.y()), &idx)) {
                    lumaview_select_index(m_handle, idx);
                    emit viewStateChanged();
                    update();
                }
            }
            return;
        }
    }

    // Double-click toggles Fit <-> 100% in Single/Filmstrip view.
    const LumaViewStatus st = lumaview_get_status(m_handle);
    if (st.has_active_image) {
        if (st.is_fit) {
            lumaview_set_zoom_100(m_handle);
        } else {
            lumaview_set_zoom_fit(m_handle);
        }
        emit viewStateChanged();
        update();
    }
}

void ViewportWindow::keyPressEvent(QKeyEvent* event) {
    emit keyPressed(event);
}

} // namespace lumaview
