/* DirectWrite shapes and trims the whole filename with per-range weight.
 * The native control paints its icons, selection, and focus before this overlay. */
#include "window_text.h"
#include "window_dwrite.h"
#include <limits.h>
#include <stdbool.h>
#include <stdlib.h>
#include <wchar.h>

static const GUID write_factory_id = {0xb859ee5a, 0xd838, 0x4b5b, {0xa2,0xe8,0x1a,0xdc,0x7d,0x93,0xdb,0x48}};
static const GUID write_renderer_id = {0xef8a8135, 0x5cc6, 0x45fe, {0x88,0x25,0xc5,0xa0,0x72,0x4e,0xb8,0x19}};
static const GUID write_snapping_id = {0xeaf3a2da, 0xecf4, 0x4d24, {0xb6,0x44,0xb3,0x4f,0x68,0x42,0x02,0x4b}};

#define WRITE_CALL(object, method, ...) (object)->lpVtbl->method((object), __VA_ARGS__)

struct DrillTextRenderer {
    DrillWriteFactory *factory;
    IUnknown *format, *params;
    DrillWriteInline *ellipsis;
    DrillWriteGdi *gdi;
    DrillWriteBitmap *bitmap;
};

static void write_release(void *object) {
    IUnknown *unknown = object;
    if (unknown) unknown->lpVtbl->Release(unknown);
}

void destroy_text_renderer(DrillTextRenderer *text) {
    if (!text) return;
    write_release(text->bitmap);
    write_release(text->gdi);
    write_release(text->ellipsis);
    write_release(text->format);
    write_release(text->params);
    write_release(text->factory);
    free(text);
}

DrillTextRenderer *create_text_renderer(void) {
    DrillTextRenderer *text = calloc(1, sizeof(*text));
    if (!text) return NULL;
    if (FAILED(DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED, &write_factory_id, (IUnknown **)&text->factory)) ||
        FAILED(WRITE_CALL(text->factory, GetGdiInterop, &text->gdi)) ||
        FAILED(WRITE_CALL(text->factory, CreateRenderingParams, &text->params))) {
        destroy_text_renderer(text);
        return NULL;
    }
    return text;
}

void update_name_font(DrillTextRenderer *text, const LOGFONTW *font) {
    IUnknown *format = NULL;
    WCHAR locale[LOCALE_NAME_MAX_LENGTH] = {0};
    GetUserDefaultLocaleName(locale, ARRAYSIZE(locale));
    if (FAILED(WRITE_CALL(text->factory, CreateTextFormat, font->lfFaceName, NULL, font->lfWeight,
        DRILL_WRITE_FONT_STYLE_NORMAL, DRILL_WRITE_FONT_STRETCH_NORMAL, (FLOAT)labs(font->lfHeight),
        locale, &format))) return;
    write_release(text->ellipsis);
    write_release(text->format);
    text->ellipsis = NULL;
    text->format = format;
    WRITE_CALL(text->factory, CreateEllipsisTrimmingSign, format, &text->ellipsis);
}

typedef struct {
    DrillWriteBitmap *bitmap;
    IUnknown *params;
    COLORREF foreground;
} DrillWritePaint;

/* The renderer and drawing context are borrowed by the synchronous Draw call. */
static HRESULT STDMETHODCALLTYPE paint_query_interface(DrillWriteRenderer *renderer, REFIID iid, void **out) {
    if (!out) return E_POINTER;
    *out = NULL;
    if (!IsEqualIID(iid, &IID_IUnknown) && !IsEqualIID(iid, &write_renderer_id) &&
        !IsEqualIID(iid, &write_snapping_id)) return E_NOINTERFACE;
    *out = renderer;
    return S_OK;
}

static ULONG STDMETHODCALLTYPE paint_ref(DrillWriteRenderer *renderer) {
    (void)renderer;
    return 1;
}

static HRESULT STDMETHODCALLTYPE paint_snapping(DrillWriteRenderer *renderer, void *context, BOOL *disabled) {
    (void)renderer;
    (void)context;
    *disabled = FALSE;
    return S_OK;
}

static HRESULT STDMETHODCALLTYPE paint_transform(DrillWriteRenderer *renderer, void *context,
                                                 DrillWriteMatrix *transform) {
    (void)renderer;
    DrillWritePaint *paint = context;
    return WRITE_CALL(paint->bitmap, GetCurrentTransform, transform);
}

static HRESULT STDMETHODCALLTYPE paint_pixels_per_dip(DrillWriteRenderer *renderer, void *context, FLOAT *dpi) {
    (void)renderer;
    DrillWritePaint *paint = context;
    *dpi = paint->bitmap->lpVtbl->GetPixelsPerDip(paint->bitmap);
    return S_OK;
}

static HRESULT STDMETHODCALLTYPE paint_glyph(DrillWriteRenderer *renderer, void *context, FLOAT x, FLOAT y,
                                             int measuring, const DrillWriteGlyphRun *glyphs,
                                             const DrillWriteGlyphDescription *description, IUnknown *effect) {
    (void)renderer;
    (void)description;
    (void)effect;
    DrillWritePaint *paint = context;
    return WRITE_CALL(paint->bitmap, DrawGlyphRun, x, y, measuring, glyphs,
                      paint->params, paint->foreground, NULL);
}

static HRESULT STDMETHODCALLTYPE paint_underline(DrillWriteRenderer *renderer, void *context, FLOAT x, FLOAT y,
                                                 const DrillWriteUnderline *underline, IUnknown *effect) {
    (void)renderer; (void)context; (void)x; (void)y; (void)underline; (void)effect;
    return S_OK; // Filename runs use weight only.
}

static HRESULT STDMETHODCALLTYPE paint_strikethrough(DrillWriteRenderer *renderer, void *context, FLOAT x, FLOAT y,
                                                     const DrillWriteStrikethrough *strike, IUnknown *effect) {
    (void)renderer; (void)context; (void)x; (void)y; (void)strike; (void)effect;
    return S_OK;
}

static HRESULT STDMETHODCALLTYPE paint_inline(DrillWriteRenderer *renderer, void *context, FLOAT x, FLOAT y,
                                              DrillWriteInline *object, BOOL sideways, BOOL rtl, IUnknown *effect) {
    return WRITE_CALL(object, Draw, context, renderer, x, y, sideways, rtl, effect);
}

static const DrillWriteRendererVtbl paint_methods = {
    paint_query_interface, paint_ref, paint_ref, paint_snapping, paint_transform, paint_pixels_per_dip,
    paint_glyph, paint_underline, paint_strikethrough, paint_inline
};

static bool ensure_surface(DrillTextRenderer *text, HDC dc, LONG width, LONG height) {
    if (!text->bitmap) {
        if (FAILED(WRITE_CALL(text->gdi, CreateBitmapRenderTarget, dc, width, height, &text->bitmap))) return false;
        // The layout and the Win32 label bounds use physical pixels.
        return SUCCEEDED(WRITE_CALL(text->bitmap, SetPixelsPerDip, 1.0f));
    }
    SIZE current;
    if (FAILED(WRITE_CALL(text->bitmap, GetSize, &current))) return false;
    return (width <= current.cx && height <= current.cy) ||
           SUCCEEDED(WRITE_CALL(text->bitmap, Resize, max(width, current.cx), max(height, current.cy)));
}

typedef struct {
    DrillTextRenderer *text;
    const char *name;
    LONG width, height;
    bool attempted;
    DrillWriteLayout *layout;
    size_t byte_offset;
    UINT32 wide_offset;
} DrillNameLayout;

static DrillWriteLayout *shape_name(const DrillNameLayout *run) {
    int length = MultiByteToWideChar(CP_UTF8, 0, run->name, -1, NULL, 0);
    if (length <= 1) return NULL;
    WCHAR *name = malloc((size_t)length * sizeof(*name));
    if (!name) return NULL;
    DrillWriteLayout *layout = NULL;
    if (MultiByteToWideChar(CP_UTF8, 0, run->name, -1, name, length)) {
        WRITE_CALL(run->text->factory, CreateTextLayout, name, length - 1, run->text->format,
                   (FLOAT)run->width, (FLOAT)run->height, &layout);
    }
    if (layout) {
        for (int i = 0; i < length - 1; ++i) {
            WORD direction;
            if (!GetStringTypeW(CT_CTYPE2, name + i, 1, &direction)) continue;
            if (direction == C2_LEFTTORIGHT) break;
            if (direction == C2_RIGHTTOLEFT) {
                WRITE_CALL(layout, SetReadingDirection, DRILL_WRITE_RTL);
                WRITE_CALL(layout, SetTextAlignment, DRILL_WRITE_ALIGNMENT_TRAILING);
                break;
            }
        }
    }
    free(name);
    return layout;
}

static void add_bold_span(void *context, size_t start, size_t length) {
    DrillNameLayout *run = context;
    if (!run->attempted) {
        run->attempted = true;
        run->layout = shape_name(run);
    }
    if (!run->layout || start < run->byte_offset || start > INT_MAX || length > INT_MAX) return;
    if (start > run->byte_offset) {
        int skipped = MultiByteToWideChar(CP_UTF8, MB_ERR_INVALID_CHARS, run->name + run->byte_offset,
                                          (int)(start - run->byte_offset), NULL, 0);
        if (!skipped) return;
        run->wide_offset += skipped;
    }
    int matched = MultiByteToWideChar(CP_UTF8, MB_ERR_INVALID_CHARS, run->name + start, (int)length, NULL, 0);
    run->byte_offset = start;
    if (matched) {
        DrillWriteRange range = {run->wide_offset, (UINT32)matched};
        WRITE_CALL(run->layout, SetFontWeight, FW_BOLD, range);
        run->byte_offset += length;
        run->wide_offset += matched;
    }
}

static void render_name(DrillTextRenderer *text, DrillWriteLayout *layout, HDC dc, RECT label,
                        RECT visible, int padding, COLORREF foreground, COLORREF background) {
    RECT area = {0, 0, visible.right - visible.left, visible.bottom - visible.top};
    if (!ensure_surface(text, dc, area.right, area.bottom)) return;
    HDC memory = text->bitmap->lpVtbl->GetMemoryDC(text->bitmap);
    SetDCBrushColor(memory, background);
    FillRect(memory, &area, GetStockObject(DC_BRUSH));
    DrillWritePaint paint = {text->bitmap, text->params, foreground};
    DrillWriteRenderer renderer = {&paint_methods};
    if (SUCCEEDED(WRITE_CALL(layout, Draw, &paint, &renderer, (FLOAT)(label.left + padding - visible.left),
                             (FLOAT)(label.top - visible.top)))) {
        BitBlt(dc, visible.left, visible.top, area.right, area.bottom, memory, 0, 0, SRCCOPY);
    }
}

void draw_highlighted_name(DrillTextRenderer *text, const DrillHighlightQuery *query,
                           const char *name, BOOL apps, HDC dc, RECT label, int padding,
                           BOOL grid, BOOL tree, COLORREF foreground, COLORREF background) {
    if (!text || !text->format || !query) return;
    RECT clip;
    if (GetClipBox(dc, &clip) <= NULLREGION) return;
    LONG available = tree ? max(label.right, clip.right) : label.right;
    DrillNameLayout run = {text, name, available - label.left - 2 * padding,
                         label.bottom - label.top, false, NULL, 0, 0};
    if (run.width <= 0 || run.height <= 0) return;
    if (apps) drill_highlight_app_spans(query, name, &run, add_bold_span);
    else drill_highlight_spans(query, name, &run, add_bold_span);
    if (!run.layout) return;

    DrillWriteTrimming trimming = {DRILL_WRITE_TRIM_CHARACTER, 0, 0};
    WRITE_CALL(run.layout, SetTrimming, &trimming, text->ellipsis);
    WRITE_CALL(run.layout, SetWordWrapping, grid ? DRILL_WRITE_WRAP : DRILL_WRITE_NO_WRAP);
    WRITE_CALL(run.layout, SetParagraphAlignment, grid ? DRILL_WRITE_PARAGRAPH_NEAR : DRILL_WRITE_PARAGRAPH_CENTER);
    if (grid) WRITE_CALL(run.layout, SetTextAlignment, DRILL_WRITE_ALIGNMENT_CENTER);
    if (tree) {
        DrillWriteMetrics metrics;
        if (SUCCEEDED(WRITE_CALL(run.layout, GetMetrics, &metrics))) {
            LONG width = (LONG)(metrics.width_with_whitespace + 1);
            label.right = min(available, max(label.right, label.left + width + 2 * padding));
        }
    }

    RECT visible;
    if (IntersectRect(&visible, &clip, &label)) {
        render_name(text, run.layout, dc, label, visible, padding, foreground, background);
    }
    write_release(run.layout);
}
