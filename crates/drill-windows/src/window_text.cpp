/* DirectWrite shapes and trims the whole filename with per-range weight.
 * The native control paints its icons, selection, and focus before this overlay. */
#include "window_text.h"
#include <d2d1.h>
#include <dwrite.h>
#include <algorithm>
#include <limits.h>
#include <stdlib.h>
#include <string.h>
#include <wchar.h>

struct DrillTextRenderer {
    IDWriteFactory *write;
    IDWriteTextFormat *format;
    IDWriteInlineObject *ellipsis;
    ID2D1Factory *draw;
    ID2D1DCRenderTarget *target;
    ID2D1SolidColorBrush *brush;
};

static void release_surface(DrillTextRenderer *text) {
    if (text->brush) text->brush->Release();
    if (text->target) text->target->Release();
    text->brush = nullptr;
    text->target = nullptr;
}

void destroy_text_renderer(DrillTextRenderer *text) {
    if (!text) return;
    release_surface(text);
    if (text->draw) text->draw->Release();
    if (text->ellipsis) text->ellipsis->Release();
    if (text->format) text->format->Release();
    if (text->write) text->write->Release();
    free(text);
}

DrillTextRenderer *create_text_renderer(void) {
    auto *text = static_cast<DrillTextRenderer *>(calloc(1, sizeof(DrillTextRenderer)));
    if (!text) return nullptr;
    HRESULT result = DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED, __uuidof(IDWriteFactory),
                                          reinterpret_cast<IUnknown **>(&text->write));
    if (SUCCEEDED(result)) result = D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, &text->draw);
    if (FAILED(result)) {
        destroy_text_renderer(text);
        return nullptr;
    }
    return text;
}

void update_name_font(DrillTextRenderer *text, const LOGFONTW *font) {
    IDWriteTextFormat *format = nullptr;
    WCHAR locale[LOCALE_NAME_MAX_LENGTH] = {};
    GetUserDefaultLocaleName(locale, ARRAYSIZE(locale));
    if (FAILED(text->write->CreateTextFormat(font->lfFaceName, nullptr,
        static_cast<DWRITE_FONT_WEIGHT>(font->lfWeight), DWRITE_FONT_STYLE_NORMAL,
        DWRITE_FONT_STRETCH_NORMAL, static_cast<FLOAT>(abs(font->lfHeight)), locale, &format))) return;
    if (text->ellipsis) text->ellipsis->Release();
    if (text->format) text->format->Release();
    text->ellipsis = nullptr;
    text->format = format;
    text->write->CreateEllipsisTrimmingSign(format, &text->ellipsis);
}

static bool ensure_surface(DrillTextRenderer *text) {
    if (text->target) return true;
    const auto properties = D2D1::RenderTargetProperties(D2D1_RENDER_TARGET_TYPE_SOFTWARE,
        D2D1::PixelFormat(DXGI_FORMAT_B8G8R8A8_UNORM, D2D1_ALPHA_MODE_IGNORE), 96.0f, 96.0f);
    if (FAILED(text->draw->CreateDCRenderTarget(&properties, &text->target))) return false;
    if (FAILED(text->target->CreateSolidColorBrush(D2D1::ColorF(D2D1::ColorF::Black), &text->brush))) {
        release_surface(text);
        return false;
    }
    return true;
}

static D2D1_COLOR_F color(COLORREF rgb) {
    return D2D1::ColorF(GetRValue(rgb) / 255.0f, GetGValue(rgb) / 255.0f, GetBValue(rgb) / 255.0f);
}

struct DrillNameLayout {
    DrillTextRenderer *text;
    const char *name;
    LONG width, height;
    bool attempted;
    IDWriteTextLayout *layout;
    size_t byte_offset;
    UINT32 wide_offset;
};

static IDWriteTextLayout *shape_name(const DrillNameLayout &run) {
    int length = MultiByteToWideChar(CP_UTF8, 0, run.name, -1, nullptr, 0);
    if (length <= 1) return nullptr;
    auto *name = static_cast<WCHAR *>(malloc(static_cast<size_t>(length) * sizeof(WCHAR)));
    if (!name) return nullptr;
    IDWriteTextLayout *layout = nullptr;
    if (MultiByteToWideChar(CP_UTF8, 0, run.name, -1, name, length)) {
        run.text->write->CreateTextLayout(name, length - 1, run.text->format,
                                          static_cast<FLOAT>(run.width),
                                          static_cast<FLOAT>(run.height), &layout);
    }
    if (layout) {
        for (int i = 0; i < length - 1; ++i) {
            WORD direction;
            if (!GetStringTypeW(CT_CTYPE2, name + i, 1, &direction)) continue;
            if (direction == C2_LEFTTORIGHT) break;
            if (direction == C2_RIGHTTOLEFT) {
                layout->SetReadingDirection(DWRITE_READING_DIRECTION_RIGHT_TO_LEFT);
                layout->SetTextAlignment(DWRITE_TEXT_ALIGNMENT_TRAILING);
                break;
            }
        }
    }
    free(name);
    return layout;
}

static void add_bold_span(void *context, size_t start, size_t length) {
    auto &run = *static_cast<DrillNameLayout *>(context);
    if (!run.attempted) {
        run.attempted = true;
        run.layout = shape_name(run);
    }
    if (!run.layout || start < run.byte_offset || start > INT_MAX || length > INT_MAX) return;
    if (start > run.byte_offset) {
        int skipped = MultiByteToWideChar(CP_UTF8, MB_ERR_INVALID_CHARS, run.name + run.byte_offset,
            static_cast<int>(start - run.byte_offset), nullptr, 0);
        if (!skipped) return;
        run.wide_offset += skipped;
    }
    int matched = MultiByteToWideChar(CP_UTF8, MB_ERR_INVALID_CHARS, run.name + start,
                                      static_cast<int>(length), nullptr, 0);
    run.byte_offset = start;
    if (matched) {
        run.layout->SetFontWeight(DWRITE_FONT_WEIGHT_BOLD,
                                   {run.wide_offset, static_cast<UINT32>(matched)});
        run.byte_offset += length;
        run.wide_offset += matched;
    }
}

void draw_highlighted_name(DrillTextRenderer *text, const DrillHighlightQuery *query,
                           const char *name, BOOL apps, HDC dc, RECT label, int padding,
                           BOOL grid, BOOL tree, COLORREF foreground, COLORREF background) {
    if (!text || !text->format || !query) return;
    RECT clip;
    if (GetClipBox(dc, &clip) <= NULLREGION) return;
    LONG available = tree ? std::max(label.right, clip.right) : label.right;
    DrillNameLayout run = {text, name, available - label.left - 2 * padding,
                         label.bottom - label.top, false, nullptr, 0, 0};
    if (run.width <= 0 || run.height <= 0) return;
    if (apps) drill_highlight_app_spans(query, name, &run, add_bold_span);
    else drill_highlight_spans(query, name, &run, add_bold_span);
    if (!run.layout) return;

    DWRITE_TRIMMING trimming = {DWRITE_TRIMMING_GRANULARITY_CHARACTER, 0, 0};
    run.layout->SetTrimming(&trimming, text->ellipsis);
    run.layout->SetWordWrapping(grid ? DWRITE_WORD_WRAPPING_WRAP : DWRITE_WORD_WRAPPING_NO_WRAP);
    run.layout->SetParagraphAlignment(grid ? DWRITE_PARAGRAPH_ALIGNMENT_NEAR : DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
    if (grid) run.layout->SetTextAlignment(DWRITE_TEXT_ALIGNMENT_CENTER);
    if (tree) {
        DWRITE_TEXT_METRICS metrics;
        if (SUCCEEDED(run.layout->GetMetrics(&metrics))) {
            LONG width = static_cast<LONG>(metrics.widthIncludingTrailingWhitespace + 1);
            label.right = std::min(available, std::max(label.right, label.left + width + 2 * padding));
        }
    }

    RECT visible;
    if (IntersectRect(&visible, &clip, &label) &&
        ensure_surface(text) && SUCCEEDED(text->target->BindDC(dc, &visible))) {
        text->brush->SetColor(color(foreground));
        text->target->BeginDraw();
        text->target->Clear(color(background));
        text->target->DrawTextLayout(D2D1::Point2F(static_cast<FLOAT>(label.left + padding - visible.left),
            static_cast<FLOAT>(label.top - visible.top)), run.layout, text->brush,
            D2D1_DRAW_TEXT_OPTIONS_CLIP);
        if (FAILED(text->target->EndDraw())) release_surface(text);
    }
    run.layout->Release();
}
