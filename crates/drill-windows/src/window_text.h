#ifndef DRILL_WINDOW_TEXT_H
#define DRILL_WINDOW_TEXT_H
#include <windows.h>
#include "../../drill-query/ffi/DrillHighlight.h"

#ifdef __cplusplus
extern "C" {
#endif

typedef struct DrillTextRenderer DrillTextRenderer;
DrillTextRenderer *create_text_renderer(void);
void destroy_text_renderer(DrillTextRenderer *);
void update_name_font(DrillTextRenderer *, const LOGFONTW *);
void draw_highlighted_name(DrillTextRenderer *, const DrillHighlightQuery *, const char *name,
                           BOOL apps, HDC, RECT label, int padding, BOOL grid, BOOL tree,
                           COLORREF foreground, COLORREF background);

#ifdef __cplusplus
}
#endif
#endif
