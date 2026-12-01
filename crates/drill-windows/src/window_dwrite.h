#ifndef DRILL_WINDOW_DWRITE_H
#define DRILL_WINDOW_DWRITE_H

/* The Windows SDK's dwrite.h declares the C++ interfaces only. Describe the
 * documented COM ABI in C for the methods used by our filename renderer.
 * MinGW exposes the same interfaces in C and checks these declarations below. */
#include <unknwn.h>
#include <stddef.h>

#define DRILL_WRITE_INTERFACE(name) \
    typedef struct name name; \
    struct name { const struct name##Vtbl *lpVtbl; }

DRILL_WRITE_INTERFACE(DrillWriteFactory);
DRILL_WRITE_INTERFACE(DrillWriteLayout);
DRILL_WRITE_INTERFACE(DrillWriteGdi);
DRILL_WRITE_INTERFACE(DrillWriteBitmap);
DRILL_WRITE_INTERFACE(DrillWriteInline);
DRILL_WRITE_INTERFACE(DrillWriteRenderer);
#undef DRILL_WRITE_INTERFACE

typedef struct DrillWriteGlyphRun DrillWriteGlyphRun;
typedef struct DrillWriteGlyphDescription DrillWriteGlyphDescription;
typedef struct DrillWriteUnderline DrillWriteUnderline;
typedef struct DrillWriteStrikethrough DrillWriteStrikethrough;
typedef void (STDMETHODCALLTYPE *DrillWriteUnused)(void);

typedef struct { FLOAT m11, m12, m21, m22, dx, dy; } DrillWriteMatrix;
typedef struct { UINT32 start, length; } DrillWriteRange;
typedef struct { int granularity; UINT32 delimiter, delimiter_count; } DrillWriteTrimming;
typedef struct {
    FLOAT left, top, width, width_with_whitespace, height, layout_width, layout_height;
    UINT32 bidi_depth, line_count;
} DrillWriteMetrics;

typedef struct DrillWriteFactoryVtbl {
    IUnknownVtbl unknown;
    DrillWriteUnused font_loaders[7];
    HRESULT (STDMETHODCALLTYPE *CreateRenderingParams)(DrillWriteFactory *, IUnknown **);
    DrillWriteUnused custom_params_and_loaders[4];
    HRESULT (STDMETHODCALLTYPE *CreateTextFormat)(DrillWriteFactory *, const WCHAR *, void *,
                                                  int, int, int, FLOAT, const WCHAR *, IUnknown **);
    DrillWriteUnused typography;
    HRESULT (STDMETHODCALLTYPE *GetGdiInterop)(DrillWriteFactory *, DrillWriteGdi **);
    HRESULT (STDMETHODCALLTYPE *CreateTextLayout)(DrillWriteFactory *, const WCHAR *, UINT32,
                                                  IUnknown *, FLOAT, FLOAT, DrillWriteLayout **);
    DrillWriteUnused compatible_layout;
    HRESULT (STDMETHODCALLTYPE *CreateEllipsisTrimmingSign)(DrillWriteFactory *, IUnknown *, DrillWriteInline **);
} DrillWriteFactoryVtbl;

typedef struct DrillWriteLayoutVtbl {
    IUnknownVtbl unknown;
    HRESULT (STDMETHODCALLTYPE *SetTextAlignment)(DrillWriteLayout *, int);
    HRESULT (STDMETHODCALLTYPE *SetParagraphAlignment)(DrillWriteLayout *, int);
    HRESULT (STDMETHODCALLTYPE *SetWordWrapping)(DrillWriteLayout *, int);
    HRESULT (STDMETHODCALLTYPE *SetReadingDirection)(DrillWriteLayout *, int);
    DrillWriteUnused flow_direction_and_tabs[2];
    HRESULT (STDMETHODCALLTYPE *SetTrimming)(DrillWriteLayout *, const DrillWriteTrimming *, DrillWriteInline *);
    DrillWriteUnused format_and_layout[22];
    HRESULT (STDMETHODCALLTYPE *SetFontWeight)(DrillWriteLayout *, int, DrillWriteRange);
    DrillWriteUnused layout_properties[25];
    HRESULT (STDMETHODCALLTYPE *Draw)(DrillWriteLayout *, void *, DrillWriteRenderer *, FLOAT, FLOAT);
    DrillWriteUnused line_metrics;
    HRESULT (STDMETHODCALLTYPE *GetMetrics)(DrillWriteLayout *, DrillWriteMetrics *);
} DrillWriteLayoutVtbl;

typedef struct DrillWriteInlineVtbl {
    IUnknownVtbl unknown;
    HRESULT (STDMETHODCALLTYPE *Draw)(DrillWriteInline *, void *, DrillWriteRenderer *,
                                      FLOAT, FLOAT, BOOL, BOOL, IUnknown *);
} DrillWriteInlineVtbl;

typedef struct DrillWriteGdiVtbl {
    IUnknownVtbl unknown;
    DrillWriteUnused font_mapping[4];
    HRESULT (STDMETHODCALLTYPE *CreateBitmapRenderTarget)(DrillWriteGdi *, HDC, UINT32, UINT32, DrillWriteBitmap **);
} DrillWriteGdiVtbl;

typedef struct DrillWriteBitmapVtbl {
    IUnknownVtbl unknown;
    HRESULT (STDMETHODCALLTYPE *DrawGlyphRun)(DrillWriteBitmap *, FLOAT, FLOAT, int,
                                              const DrillWriteGlyphRun *, IUnknown *, COLORREF, RECT *);
    HDC (STDMETHODCALLTYPE *GetMemoryDC)(DrillWriteBitmap *);
    FLOAT (STDMETHODCALLTYPE *GetPixelsPerDip)(DrillWriteBitmap *);
    HRESULT (STDMETHODCALLTYPE *SetPixelsPerDip)(DrillWriteBitmap *, FLOAT);
    HRESULT (STDMETHODCALLTYPE *GetCurrentTransform)(DrillWriteBitmap *, DrillWriteMatrix *);
    DrillWriteUnused set_transform;
    HRESULT (STDMETHODCALLTYPE *GetSize)(DrillWriteBitmap *, SIZE *);
    HRESULT (STDMETHODCALLTYPE *Resize)(DrillWriteBitmap *, UINT32, UINT32);
} DrillWriteBitmapVtbl;

typedef struct DrillWriteRendererVtbl {
    HRESULT (STDMETHODCALLTYPE *QueryInterface)(DrillWriteRenderer *, REFIID, void **);
    ULONG (STDMETHODCALLTYPE *AddRef)(DrillWriteRenderer *);
    ULONG (STDMETHODCALLTYPE *Release)(DrillWriteRenderer *);
    HRESULT (STDMETHODCALLTYPE *IsPixelSnappingDisabled)(DrillWriteRenderer *, void *, BOOL *);
    HRESULT (STDMETHODCALLTYPE *GetCurrentTransform)(DrillWriteRenderer *, void *, DrillWriteMatrix *);
    HRESULT (STDMETHODCALLTYPE *GetPixelsPerDip)(DrillWriteRenderer *, void *, FLOAT *);
    HRESULT (STDMETHODCALLTYPE *DrawGlyphRun)(DrillWriteRenderer *, void *, FLOAT, FLOAT, int,
                                            const DrillWriteGlyphRun *, const DrillWriteGlyphDescription *, IUnknown *);
    HRESULT (STDMETHODCALLTYPE *DrawUnderline)(DrillWriteRenderer *, void *, FLOAT, FLOAT,
                                              const DrillWriteUnderline *, IUnknown *);
    HRESULT (STDMETHODCALLTYPE *DrawStrikethrough)(DrillWriteRenderer *, void *, FLOAT, FLOAT,
                                                  const DrillWriteStrikethrough *, IUnknown *);
    HRESULT (STDMETHODCALLTYPE *DrawInlineObject)(DrillWriteRenderer *, void *, FLOAT, FLOAT,
                                                  DrillWriteInline *, BOOL, BOOL, IUnknown *);
} DrillWriteRendererVtbl;

enum {
    DRILL_WRITE_FONT_STYLE_NORMAL = 0,
    DRILL_WRITE_FONT_STRETCH_NORMAL = 5,
    DRILL_WRITE_ALIGNMENT_TRAILING = 1,
    DRILL_WRITE_ALIGNMENT_CENTER = 2,
    DRILL_WRITE_PARAGRAPH_NEAR = 0,
    DRILL_WRITE_PARAGRAPH_CENTER = 2,
    DRILL_WRITE_WRAP = 0,
    DRILL_WRITE_NO_WRAP = 1,
    DRILL_WRITE_RTL = 1,
    DRILL_WRITE_TRIM_CHARACTER = 1,
};

#if defined(__MINGW32__)
#include <dwrite.h>
#define DRILL_WRITE_CHECK(type, method) \
    _Static_assert(offsetof(DrillWrite##type##Vtbl, method) == offsetof(IDWrite##type##Vtbl, method), #method)
_Static_assert(sizeof(DrillWriteMatrix) == sizeof(DWRITE_MATRIX), "DWRITE_MATRIX");
_Static_assert(sizeof(DrillWriteRange) == sizeof(DWRITE_TEXT_RANGE), "DWRITE_TEXT_RANGE");
_Static_assert(sizeof(DrillWriteTrimming) == sizeof(DWRITE_TRIMMING), "DWRITE_TRIMMING");
_Static_assert(sizeof(DrillWriteMetrics) == sizeof(DWRITE_TEXT_METRICS), "DWRITE_TEXT_METRICS");
DRILL_WRITE_CHECK(Factory, CreateRenderingParams);
DRILL_WRITE_CHECK(Factory, CreateTextFormat);
DRILL_WRITE_CHECK(Factory, GetGdiInterop);
DRILL_WRITE_CHECK(Factory, CreateTextLayout);
DRILL_WRITE_CHECK(Factory, CreateEllipsisTrimmingSign);
_Static_assert(offsetof(DrillWriteLayoutVtbl, SetTextAlignment) == offsetof(IDWriteTextLayoutVtbl, SetTextAlignment),
               "SetTextAlignment");
_Static_assert(offsetof(DrillWriteLayoutVtbl, SetTrimming) == offsetof(IDWriteTextLayoutVtbl, SetTrimming),
               "SetTrimming");
_Static_assert(offsetof(DrillWriteLayoutVtbl, SetFontWeight) == offsetof(IDWriteTextLayoutVtbl, SetFontWeight),
               "SetFontWeight");
_Static_assert(offsetof(DrillWriteLayoutVtbl, Draw) == offsetof(IDWriteTextLayoutVtbl, Draw), "Draw");
_Static_assert(offsetof(DrillWriteLayoutVtbl, GetMetrics) == offsetof(IDWriteTextLayoutVtbl, GetMetrics), "GetMetrics");
_Static_assert(offsetof(DrillWriteInlineVtbl, Draw) == offsetof(IDWriteInlineObjectVtbl, Draw), "Inline Draw");
_Static_assert(offsetof(DrillWriteGdiVtbl, CreateBitmapRenderTarget) == offsetof(IDWriteGdiInteropVtbl,
               CreateBitmapRenderTarget), "CreateBitmapRenderTarget");
_Static_assert(offsetof(DrillWriteBitmapVtbl, DrawGlyphRun) == offsetof(IDWriteBitmapRenderTargetVtbl, DrawGlyphRun),
               "Bitmap DrawGlyphRun");
_Static_assert(offsetof(DrillWriteBitmapVtbl, Resize) == offsetof(IDWriteBitmapRenderTargetVtbl, Resize), "Resize");
_Static_assert(sizeof(DrillWriteRendererVtbl) == sizeof(IDWriteTextRendererVtbl), "IDWriteTextRenderer");
#undef DRILL_WRITE_CHECK
#else
typedef enum { DWRITE_FACTORY_TYPE_SHARED = 0 } DWRITE_FACTORY_TYPE;
HRESULT WINAPI DWriteCreateFactory(DWRITE_FACTORY_TYPE type, REFIID iid, IUnknown **factory);
#endif
#endif
