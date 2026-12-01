#ifndef DRILL_HIGHLIGHT_H
#define DRILL_HIGHLIGHT_H
#include <stddef.h>

#ifdef __cplusplus
extern "C" {
#endif

typedef struct DrillHighlightQuery DrillHighlightQuery;
typedef void (*DrillHighlightCallback)(void *context, size_t start, size_t length);

/* Prepare once per query. Names and queries are NUL-terminated UTF-8.
 * Spans are delivered synchronously in ascending UTF-8 byte order.
 * The handle and name must remain live until the call returns. */
DrillHighlightQuery *drill_highlight_prepare(const char *query);
void drill_highlight_spans(const DrillHighlightQuery *, const char *name,
                           void *context, DrillHighlightCallback emit);
/* Use for an app file basename, including its extension. An exact application
 * stem match takes precedence over normal filename spans. */
void drill_highlight_app_spans(const DrillHighlightQuery *, const char *name,
                               void *context, DrillHighlightCallback emit);
void drill_highlight_free(DrillHighlightQuery *);

#ifdef __cplusplus
}
#endif
#endif
