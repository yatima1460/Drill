#ifndef DRILL_WINDOW_ICON_SLOTS_H
#define DRILL_WINDOW_ICON_SLOTS_H
#include <stdint.h>

enum { ICON_DEFAULT_SLOTS = 192, ICON_MAX_SLOTS = 2048, ICON_TYPE_MARGIN = 64 };

static int icon_grid_slot_limit(int32_t width, int32_t height, unsigned dx, unsigned dy) {
    if (width <= 0 || height <= 0 || !dx || !dy) return ICON_DEFAULT_SLOTS;
    // Include a partially visible tile at either edge and room for shared
    // file-type icons completed while thumbnails are arriving.
    uint64_t columns = (uint64_t)(width - 1) / dx + 2;
    uint64_t rows = (uint64_t)(height - 1) / dy + 2;
    uint64_t slots = columns * rows + ICON_TYPE_MARGIN;
    if (slots > ICON_MAX_SLOTS) return ICON_MAX_SLOTS;
    return slots < ICON_DEFAULT_SLOTS ? ICON_DEFAULT_SLOTS : (int)slots;
}

static int icon_next_slot(int count, int limit, const uint64_t *used) {
    if (count < limit) return count;
    int oldest = 0;
    for (int i = 1; i < count; ++i)
        if (used[i] < used[oldest]) oldest = i;
    return oldest;
}
#endif
