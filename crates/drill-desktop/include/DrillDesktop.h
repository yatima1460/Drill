#ifndef DRILL_DESKTOP_H
#define DRILL_DESKTOP_H
#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>
#include "../../drill-query/ffi/DrillHighlight.h"
#define DRILL_DEFAULT_PAGE_SIZE 10000u
#ifdef _WIN32
typedef uint16_t DrillPathChar;
#else
typedef char DrillPathChar;
#endif

/* All calls are serialized on the UI thread. Borrowed text and paths must
 * be copied before a model mutation or a nested menu/dialog event loop. */
typedef struct DrillModel DrillModel;
typedef struct {
    uint64_t revision, icon_revision; /* icon_revision covers icons and thumbnails */
    size_t count;
    int64_t selected_index; /* -1 means no selection */
    const char *status;
    bool can_stop, can_continue;
    bool poll_again; /* A full batch was delivered. Schedule another UI turn. */
} DrillState;
typedef struct {
    const char *cells[4]; /* UTF-8 Name, parent Path, Size, Date */
    const DrillPathChar *path; /* NUL-terminated original filename encoding */
    bool directory, registered_app, app_bundle;
    bool image_thumbnail; /* Candidate for an asynchronous image preview */
    const char *desktop_id; /* registered GIO desktop ID, otherwise NULL */
} DrillRow;
typedef struct {
    uint64_t id, parent_id; /* parent_id is 0 for a root */
    uint64_t row_id; /* 0 for a folder added only to show the hierarchy */
    size_t row_index; /* current flat row index, SIZE_MAX for a synthetic folder */
    const char *name; /* UTF-8, borrowed until the next tree sync or model mutation */
} DrillTreeNode;
void drill_query(DrillModel *, const char *utf8, bool apps);
DrillState drill_tick(DrillModel *);
void drill_stop(DrillModel *);
void drill_continue(DrillModel *);
/* Set the live result page size. A limit of 0 disables paging. */
void drill_model_set_page_size(DrillModel *, uint32_t limit);
void drill_sort(DrillModel *, unsigned column);
void drill_select(DrillModel *, uint64_t id); /* 0 clears selection */
uint64_t drill_row_id(const DrillModel *, size_t index); /* 0 if absent */
size_t drill_row_index(const DrillModel *, uint64_t id); /* SIZE_MAX if absent */
bool drill_row(const DrillModel *, uint64_t id, DrillRow *out);
uint64_t drill_tree_revision(const DrillModel *); /* result changes only */
/* Changes when results may have been inserted or reordered before the tail. */
uint64_t drill_tree_order_revision(const DrillModel *);
/* Prepare the tree for the current result revision. Parents precede children
 * and siblings follow display order. Node indices are append-only while the
 * order revision stays constant. Node IDs stay stable until a query reset. */
size_t drill_tree_node_count(DrillModel *);
bool drill_tree_node(const DrillModel *, size_t index, DrillTreeNode *out);
/* Read an actionable node in row insertion order, including a folder
 * promoted from a synthetic node in an earlier batch. */
bool drill_tree_row_node(const DrillModel *, size_t insertion_index, DrillTreeNode *out);
/* 32x32 straight RGBA. 1 ready, 0 pending, -1 use platform fallback. */
int drill_embedded_icon(DrillModel *, uint64_t id, bool exe, bool appimage, uint8_t rgba[4096]);
#define DRILL_THUMBNAIL_SIDE 96
#define DRILL_THUMBNAIL_BYTES (DRILL_THUMBNAIL_SIDE * DRILL_THUMBNAIL_SIDE * 4)
/* 96x96 straight RGBA. 1 ready, 0 pending, -1 use platform fallback. */
int drill_thumbnail(DrillModel *, uint64_t id, uint8_t rgba[DRILL_THUMBNAIL_BYTES]);
/* Implemented by the target SDK adapter. Model remains owned by Rust. */
int drill_native_run(DrillModel *);
#endif
