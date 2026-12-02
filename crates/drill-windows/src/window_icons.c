#include <windows.h>
#include <commctrl.h>
#include <shellapi.h>
#include <shobjidl.h>
#include <objbase.h>
#include <wchar.h>
#include <stdlib.h>
#include <string.h>
#include "../../drill-desktop/include/DrillDesktop.h"
#include "window_icon_path.h"
#include "window_icon_slots.h"

enum { ICON_SIDE = 32, MAX_ICON_SIDE = 256, TYPE_JOBS = ICON_TYPE_MARGIN };
static const WCHAR type_worker_property[] = L"software.drill.TypeIcons";

typedef struct {
    enum { TYPE_FREE, TYPE_QUEUED, TYPE_LOADING, TYPE_DONE } state;
    uint64_t id, generation;
    DrillTypeName extension;
    WCHAR path[MAX_PATH];
    bool directory;
    HICON icon;
} DrillTypeJob;

typedef struct {
    SRWLOCK lock;
    CONDITION_VARIABLE changed;
    HWND table, tree;
    bool closing;
    DrillTypeJob jobs[TYPE_JOBS];
} DrillTypeWorker;

typedef struct {
    uint64_t id;  // Row artwork uses the model's stable ID. Types share an entry.
    DrillTypeName extension;
    int small_index, large_index;
    bool thumbnail_missing;
} DrillIconSlot;

typedef struct DrillWinIcons {
    HWND owner, table, tree;
    DrillModel *model;
    DrillTypeWorker *worker;
    HIMAGELIST images, large_images;
    int file, folder, application, large_file, large_folder, large_application;
    int count, slot_limit, size, large_size;
    uint64_t clock, generation;
    uint64_t misses[512];
    DrillIconSlot slots[ICON_MAX_SLOTS];
    uint64_t used[ICON_MAX_SLOTS];
} DrillWinIcons;

// The Shell can return a transparent placeholder, particularly under Wine.
static bool shell_bitmap_visible(HBITMAP color, LONG width, LONG height) {
    RGBQUAD pixels[ICON_SIDE * ICON_SIDE];
    BITMAPINFO layout = {0};
    layout.bmiHeader.biSize = sizeof(layout.bmiHeader);
    layout.bmiHeader.biWidth = width;
    layout.bmiHeader.biHeight = -height;
    layout.bmiHeader.biPlanes = 1;
    layout.bmiHeader.biBitCount = 32;
    layout.bmiHeader.biCompression = BI_RGB;
    HDC dc = CreateCompatibleDC(NULL);
    if (!dc) return false;
    int rows = GetDIBits(dc, color, 0, (UINT)height, pixels, &layout, DIB_RGB_COLORS);
    DeleteDC(dc);
    if (rows != height) return false;
    for (LONG i = 0; i < width * height; ++i)
        if (pixels[i].rgbReserved) return true;
    return false;
}

static HICON cached_shell_icon(const WCHAR *path) {
    IShellItemImageFactory *factory = NULL;
    if (FAILED(SHCreateItemFromParsingName(path, NULL, &IID_IShellItemImageFactory,
                                            (void **)&factory))) return NULL;
    HBITMAP color = NULL;
    SIZE size = {ICON_SIDE, ICON_SIDE};
    // Windows can return Explorer's cached per-instance icon, including a
    // customized folder icon. Never ask it to extract from a file or icon URL.
    HRESULT hr = factory->lpVtbl->GetImage(factory, size, SIIGBF_ICONONLY | SIIGBF_INCACHEONLY, &color);
    factory->lpVtbl->Release(factory);
    BITMAP bitmap;
    HICON icon = NULL;
    if (SUCCEEDED(hr) && color && GetObjectW(color, sizeof(bitmap), &bitmap) == sizeof(bitmap) &&
        bitmap.bmWidth > 0 && bitmap.bmWidth <= ICON_SIDE &&
        bitmap.bmHeight > 0 && bitmap.bmHeight <= ICON_SIDE &&
        shell_bitmap_visible(color, bitmap.bmWidth, bitmap.bmHeight)) {
        BYTE bits[ICON_SIDE * ICON_SIDE / 8] = {0};
        HBITMAP mask = CreateBitmap(bitmap.bmWidth, bitmap.bmHeight, 1, 1, bits);
        if (mask) {
            ICONINFO info = {0};
            info.fIcon = TRUE;
            info.hbmColor = color;
            info.hbmMask = mask;
            icon = CreateIconIndirect(&info);
            DeleteObject(mask);
        }
    }
    if (color) DeleteObject(color);
    return icon;
}

static HICON local_item_icon(const WCHAR *path, bool directory) {
    DrillPinnedIcon pin;
    if (!pin_icon_path(path, directory, &pin)) return NULL;
    HICON icon = cached_shell_icon(pin.path);
    unpin_icon_path(&pin);
    return icon;
}

static DWORD WINAPI type_icon_thread(void *data) {
    DrillTypeWorker *worker = data;
    HRESULT com = CoInitializeEx(NULL, COINIT_APARTMENTTHREADED);
    AcquireSRWLockExclusive(&worker->lock);
    while (!worker->closing) {
        DrillTypeJob *job = NULL;
        for (unsigned i = 0; i < TYPE_JOBS; ++i) {
            if (worker->jobs[i].state == TYPE_QUEUED) {
                job = &worker->jobs[i];
                break;
            }
        }
        if (!job) {
            SleepConditionVariableSRW(&worker->changed, &worker->lock, INFINITE, 0);
            continue;
        }
        // A loading slot stays reserved until this worker publishes the result.
        job->state = TYPE_LOADING;
        ReleaseSRWLockExclusive(&worker->lock);
        HICON icon = NULL;
        if (SUCCEEDED(com) && job->id) {
            icon = local_item_icon(job->path, job->directory);
        } else if (SUCCEEDED(com)) {
            SHFILEINFOW info = {0};
            SHGetFileInfoW(job->extension, FILE_ATTRIBUTE_NORMAL, &info, sizeof(info),
                           SHGFI_USEFILEATTRIBUTES | SHGFI_ICON | SHGFI_LARGEICON);
            icon = info.hIcon;
        }
        AcquireSRWLockExclusive(&worker->lock);
        job->icon = icon;
        job->state = TYPE_DONE;
        if (!worker->closing && GetPropW(worker->table, type_worker_property) == worker) {
            InvalidateRect(worker->table, NULL, FALSE);
            InvalidateRect(worker->tree, NULL, FALSE);
        }
    }
    ReleaseSRWLockExclusive(&worker->lock);
    for (unsigned i = 0; i < TYPE_JOBS; ++i)
        if (worker->jobs[i].icon) DestroyIcon(worker->jobs[i].icon);
    if (SUCCEEDED(com)) CoUninitialize();
    free(worker);
    return 0;
}

static DrillTypeWorker *start_type_worker(HWND table, HWND tree) {
    DrillTypeWorker *worker = calloc(1, sizeof(*worker));
    if (!worker) return NULL;
    InitializeSRWLock(&worker->lock);
    InitializeConditionVariable(&worker->changed);
    worker->table = table;
    worker->tree = tree;
    if (SetPropW(table, type_worker_property, worker)) {
        HANDLE thread = CreateThread(NULL, 0, type_icon_thread, worker, 0, NULL);
        if (thread) {
            CloseHandle(thread);
            return worker;
        }
        RemovePropW(table, type_worker_property);
    }
    free(worker);
    return NULL;
}

// Take a completed icon or enqueue its type. Failed lookups stay cached until
// another type needs the slot. Excess requests retry on the next invalidation.
static HICON request_shell_icon(DrillWinIcons *icons, uint64_t id, const WCHAR *extension,
                                const WCHAR *path, size_t length, bool directory) {
    DrillTypeWorker *worker = icons->worker;
    if (!worker) return NULL;
    HICON result = NULL;
    DrillTypeJob *available = NULL;
    AcquireSRWLockExclusive(&worker->lock);
    for (unsigned i = 0; i < TYPE_JOBS; ++i) {
        DrillTypeJob *job = &worker->jobs[i];
        if (job->state != TYPE_FREE && job->id == id &&
            (id ? job->generation == icons->generation : same_icon_type(extension, job->extension))) {
            if (job->state == TYPE_DONE && (id || job->icon)) {
                result = job->icon;
                job->icon = NULL;
                job->state = TYPE_FREE;
                if (id && !result) icons->misses[id % ARRAYSIZE(icons->misses)] = id;
            }
            ReleaseSRWLockExclusive(&worker->lock);
            return result;
        }
        if (job->state == TYPE_FREE || (!available && job->state == TYPE_DONE))
            available = job;
    }
    if (available) {
        if (available->icon) DestroyIcon(available->icon);
        available->icon = NULL;
        available->id = id;
        available->generation = icons->generation;
        available->directory = directory;
        if (id) memcpy(available->path, path, (length + 1) * sizeof(WCHAR));
        else memcpy(available->extension, extension, (wcslen(extension) + 1) * sizeof(WCHAR));
        available->state = TYPE_QUEUED;
        WakeConditionVariable(&worker->changed);
    }
    ReleaseSRWLockExclusive(&worker->lock);
    return NULL;
}

// Weight color by alpha so transparent neighbors do not tint the thumbnail.
// Return straight BGRA because the image list premultiplies while drawing.
static void scaled_pixel(uint8_t *pixel, const uint8_t *rgba, int source, int side, int x, int y) {
    int left = x * source, right = left + source;
    int top = y * source, bottom = top + source;
    unsigned alpha = 0, colors[3] = {0};
    for (int sy = top / side; sy * side < bottom; ++sy) {
        int height = min(bottom, (sy + 1) * side) - max(top, sy * side);
        for (int sx = left / side; sx * side < right; ++sx) {
            int width = min(right, (sx + 1) * side) - max(left, sx * side);
            const uint8_t *sample = rgba + 4 * (sy * source + sx);
            unsigned weighted = (unsigned)(width * height) * sample[3];
            alpha += weighted;
            for (int i = 0; i < 3; ++i) colors[i] += weighted * sample[2 - i];
        }
    }
    unsigned area = (unsigned)(source * source);
    pixel[3] = (uint8_t)((alpha + area / 2) / area);
    for (int i = 0; i < 3; ++i) pixel[i] = alpha ? (uint8_t)((colors[i] + alpha / 2) / alpha) : 0;
}

static HICON rgba_result_icon(const uint8_t *rgba, int source, int side) {
    BITMAPINFO info = {0};
    info.bmiHeader.biSize = sizeof(info.bmiHeader);
    info.bmiHeader.biWidth = side;
    info.bmiHeader.biHeight = -side;
    info.bmiHeader.biPlanes = 1;
    info.bmiHeader.biBitCount = 32;
    info.bmiHeader.biCompression = BI_RGB;
    uint8_t *pixels = NULL;
    HBITMAP color = CreateDIBSection(NULL, &info, DIB_RGB_COLORS, (void **)&pixels, NULL, 0);
    if (!color) return NULL;
    // CreateBitmap pads each monochrome scan line to a 16-bit boundary.
    BYTE mask_bits[MAX_ICON_SIDE * MAX_ICON_SIDE / 8] = {0};
    int mask_stride = (side + 15) / 16 * 2;
    for (int y = 0; y < side; ++y) {
        for (int x = 0; x < side; ++x, pixels += 4) {
            if (source == side) {
                const uint8_t *sample = rgba + 4 * (y * side + x);
                pixels[0] = sample[2];
                pixels[1] = sample[1];
                pixels[2] = sample[0];
                pixels[3] = sample[3];
            } else {
                scaled_pixel(pixels, rgba, source, side, x, y);
            }
            if (!pixels[3]) mask_bits[y * mask_stride + x / 8] |= (BYTE)(0x80 >> (x % 8));
        }
    }
    HBITMAP mask = CreateBitmap(side, side, 1, 1, mask_bits);
    HICON icon = NULL;
    if (mask) {
        ICONINFO image = {0};
        image.fIcon = TRUE;
        image.hbmMask = mask;
        image.hbmColor = color;
        icon = CreateIconIndirect(&image);
        DeleteObject(mask);
    }
    DeleteObject(color);
    return icon;
}

static int stock_list_icon(HIMAGELIST images, SHSTOCKICONID id) {
    SHSTOCKICONINFO info = {0};
    info.cbSize = sizeof(info);
    HICON icon = NULL;
    if (SUCCEEDED(SHGetStockIconInfo(id, SHGSI_ICON | SHGSI_LARGEICON, &info))) icon = info.hIcon;
    if (!icon && id == SIID_FOLDER) {
        // Wine versions that expose no stock HICON still supply the Shell's
        // folder image for a synthetic name with directory attributes.
        SHFILEINFOW folder = {0};
        if (SHGetFileInfoW(L"folder", FILE_ATTRIBUTE_DIRECTORY, &folder, sizeof(folder),
                           SHGFI_ICON | SHGFI_LARGEICON | SHGFI_USEFILEATTRIBUTES)) {
            icon = folder.hIcon;
        }
    }
    if (icon) {
        int index = ImageList_AddIcon(images, icon);
        DestroyIcon(icon);
        if (index >= 0) return index;
    }
    return ImageList_AddIcon(images, LoadIconW(NULL, MAKEINTRESOURCEW(32512))); // IDI_APPLICATION
}

void drill_win_icons_reset(DrillWinIcons *icons) {
    if (!icons) return;
    // Resolve at runtime for older SDKs and Windows versions.
    union { FARPROC proc; UINT (WINAPI *call)(HWND); } dpi = {
        GetProcAddress(GetModuleHandleW(L"user32.dll"), "GetDpiForWindow")
    };
    UINT scale = dpi.call ? dpi.call(icons->owner) : 96;
    if (!scale) scale = 96;
    int size = min(MulDiv(ICON_SIDE, (int)scale, 96), 192);
    int large = min(MulDiv(DRILL_THUMBNAIL_SIDE, (int)scale, 96), MAX_ICON_SIDE);
    icons->count = 0;
    icons->slot_limit = ICON_DEFAULT_SLOTS;
    icons->clock = 0;
    ++icons->generation;
    memset(icons->misses, 0, sizeof(icons->misses));
    if (icons->worker) {
        AcquireSRWLockExclusive(&icons->worker->lock);
        for (unsigned i = 0; i < TYPE_JOBS; ++i) {
            DrillTypeJob *job = &icons->worker->jobs[i];
            if (job->id && job->state != TYPE_LOADING) {
                if (job->icon) DestroyIcon(job->icon);
                job->state = TYPE_FREE;
                job->icon = NULL;
            }
        }
        ReleaseSRWLockExclusive(&icons->worker->lock);
    }
    if (icons->images && icons->large_images && icons->size == size && icons->large_size == large) return;
    icons->size = size;
    icons->large_size = large;
    for (unsigned i = 0; i < ARRAYSIZE(icons->slots); ++i)
        icons->slots[i].small_index = icons->slots[i].large_index = -1;
    HIMAGELIST images = ImageList_Create(size, size, ILC_COLOR32 | ILC_MASK, 3, 8);
    HIMAGELIST previous = icons->images, previous_large = icons->large_images;
    icons->large_images = ImageList_Create(large, large, ILC_COLOR32 | ILC_MASK, 3, 8);
    if (icons->large_images) {
        icons->large_file = stock_list_icon(icons->large_images, SIID_DOCNOASSOC);
        icons->large_folder = stock_list_icon(icons->large_images, SIID_FOLDER);
        icons->large_application = stock_list_icon(icons->large_images, SIID_APPLICATION);
    }
    icons->images = images;
    icons->file = images ? stock_list_icon(images, SIID_DOCNOASSOC) : -1;
    icons->folder = images ? stock_list_icon(images, SIID_FOLDER) : -1;
    icons->application = images ? stock_list_icon(images, SIID_APPLICATION) : -1;
    ListView_SetImageList(icons->table, images, LVSIL_SMALL);
    ListView_SetImageList(icons->table, icons->large_images, LVSIL_NORMAL);
    TreeView_SetImageList(icons->tree, images, TVSIL_NORMAL);
    if (previous) ImageList_Destroy(previous);
    if (previous_large) ImageList_Destroy(previous_large);
}

void drill_win_icons_prepare_view(DrillWinIcons *icons, bool grid) {
    if (!icons) return;
    RECT client;
    icons->slot_limit = ICON_DEFAULT_SLOTS;
    if (grid && GetClientRect(icons->table, &client)) {
        DWORD spacing = (DWORD)SendMessageW(icons->table, LVM_GETITEMSPACING, FALSE, 0);
        // Image-list backing storage grows only as new images arrive. Keep
        // existing slots through view changes and transient window resizes.
        icons->slot_limit = icon_grid_slot_limit(client.right, client.bottom, LOWORD(spacing), HIWORD(spacing));
    }
}

DrillWinIcons *drill_win_icons_create(HWND owner, HWND table, HWND tree, DrillModel *model) {
    DrillWinIcons *icons = calloc(1, sizeof(*icons));
    if (icons) {
        icons->owner = owner;
        icons->table = table;
        icons->tree = tree;
        icons->model = model;
        icons->worker = start_type_worker(table, tree);
        drill_win_icons_reset(icons);
    }
    return icons;
}

void drill_win_icons_destroy(DrillWinIcons *icons) {
    if (!icons) return;
    DrillTypeWorker *worker = icons->worker;
    if (worker) {
        AcquireSRWLockExclusive(&worker->lock);
        if (GetPropW(icons->table, type_worker_property) == worker)
            RemovePropW(icons->table, type_worker_property);
        worker->closing = true;
        WakeConditionVariable(&worker->changed);
        ReleaseSRWLockExclusive(&worker->lock);
        // The worker releases itself even if Windows is still resolving a type.
    }
    if (icons->images) {
        if (IsWindow(icons->table) && ListView_GetImageList(icons->table, LVSIL_SMALL) == icons->images)
            ListView_SetImageList(icons->table, NULL, LVSIL_SMALL);
        if (IsWindow(icons->tree)) TreeView_SetImageList(icons->tree, NULL, TVSIL_NORMAL);
        ImageList_Destroy(icons->images);
    }
    if (icons->large_images) {
        if (IsWindow(icons->table)) ListView_SetImageList(icons->table, NULL, LVSIL_NORMAL);
        ImageList_Destroy(icons->large_images);
    }
    free(icons);
}

// The owner-data table requests each index while painting. Reuse the least
// recently drawn slot so scrolling an arbitrarily large search stays bounded.
static int find_list_icon(DrillWinIcons *icons, uint64_t id, const WCHAR *extension) {
    for (int i = 0; i < icons->count; ++i) {
        DrillIconSlot *slot = &icons->slots[i];
        if (icons->used[i] && slot->id == id && (id || same_icon_type(slot->extension, extension))) {
            icons->used[i] = ++icons->clock;
            return i;
        }
    }
    return -1;
}

static void remember_icon_slot(DrillWinIcons *icons, int slot, uint64_t id, const WCHAR *extension,
                               bool thumbnail_missing) {
    if (slot == icons->count) ++icons->count;
    icons->slots[slot].id = id;
    icons->slots[slot].thumbnail_missing = thumbnail_missing;
    icons->used[slot] = ++icons->clock;
    if (!id) memcpy(icons->slots[slot].extension, extension, (wcslen(extension) + 1) * sizeof(WCHAR));
}

static int store_list_icon(DrillWinIcons *icons, uint64_t id, const WCHAR *extension,
                           HICON image, HICON large_image) {
    int slot = icon_next_slot(icons->count, icons->slot_limit, icons->used);
    DrillIconSlot *entry = &icons->slots[slot];
    int index = ImageList_ReplaceIcon(icons->images, entry->small_index, image);
    int large_index = !icons->large_images || index < 0 ? -1 :
        ImageList_ReplaceIcon(icons->large_images, entry->large_index, large_image ? large_image : image);
    DestroyIcon(image);
    if (large_image) DestroyIcon(large_image);
    if (index < 0) return -1;
    entry->small_index = index;
    if (icons->large_images && large_index < 0) {
        // The small image changed. Drop its old cache key and let a later
        // paint retry the missing large image without binding it to that key.
        icons->used[slot] = 0;
        return -1;
    }
    entry->large_index = large_index;
    remember_icon_slot(icons, slot, id, extension, false);
    return slot;
}

static int icon_index(const DrillWinIcons *icons, int slot, bool large, int fallback) {
    if (slot < 0) return fallback;
    int index = large ? icons->slots[slot].large_index : icons->slots[slot].small_index;
    return index < 0 ? fallback : index;
}

int drill_win_icons_get(DrillWinIcons *icons, uint64_t id, bool exe, bool appimage, bool large, bool painting) {
    if (!icons || !(large ? icons->large_images : icons->images) || !id) return -1;
    DrillRow row;
    if (!drill_row(icons->model, id, &row)) return -1;
    int file = large ? icons->large_file : icons->file;
    int folder = large ? icons->large_folder : icons->folder;
    int application = large ? icons->large_application : icons->application;
    int fallback = row.app_bundle ? application : row.directory ? folder : file;
    const WCHAR *path = (const WCHAR *)row.path;
    DrillTypeName extension;
    icon_type_name(path, extension);
    int cached = find_list_icon(icons, id, NULL);
    if (cached >= 0 && !icons->slots[cached].thumbnail_missing) return icon_index(icons, cached, large, fallback);
    if (row.image_thumbnail && painting && cached < 0) {
        uint8_t rgba[DRILL_THUMBNAIL_BYTES];
        int status = drill_thumbnail(icons->model, id, rgba);
        if (status < 0) {
            // Hold the negative for this viewport without creating a raster
            // or preventing the shared extension icon from arriving later.
            int slot = icon_next_slot(icons->count, icons->slot_limit, icons->used);
            remember_icon_slot(icons, slot, id, NULL, true);
        } else if (status == 1) {
            HICON small_image = rgba_result_icon(rgba, DRILL_THUMBNAIL_SIDE, icons->size);
            HICON large_image = icons->large_images ?
                rgba_result_icon(rgba, DRILL_THUMBNAIL_SIDE, icons->large_size) : NULL;
            if (small_image && (large_image || !icons->large_images)) {
                int slot = store_list_icon(icons, id, NULL, small_image, large_image);
                if (slot >= 0) return icon_index(icons, slot, large, fallback);
            } else {
                if (small_image) DestroyIcon(small_image);
                if (large_image) DestroyIcon(large_image);
            }
        }
    }
    // Copy the borrowed native path before any model mutation. Long or verbatim
    // paths still open losslessly and use a file-type icon for display.
    if (!row.image_thumbnail && icons->misses[id % ARRAYSIZE(icons->misses)] != id &&
        !icon_source_extension(extension)) {
        size_t length = 0;
        while (length < MAX_PATH && path[length]) ++length;
        if (length < MAX_PATH) {
            HICON image = request_shell_icon(icons, id, NULL, path, length, row.directory);
            if (image) return icon_index(icons, store_list_icon(icons, id, NULL, image, NULL), large, fallback);
        }
    }
    bool embedded_file = (exe && same_icon_type(extension, L".exe")) ||
                         (appimage && same_icon_type(extension, L".appimage"));
    if (row.app_bundle || (!row.directory && embedded_file)) {
        uint8_t rgba[ICON_SIDE * ICON_SIDE * 4];
        if (drill_embedded_icon(icons->model, id, exe, appimage, rgba) == 1) {
            HICON image = rgba_result_icon(rgba, ICON_SIDE, ICON_SIDE);
            if (image) return icon_index(icons, store_list_icon(icons, id, NULL, image, NULL), large, fallback);
        }
    }
    if (row.app_bundle || row.directory || !*extension) return fallback;
    int index = find_list_icon(icons, 0, extension);
    if (index >= 0) return icon_index(icons, index, large, fallback);
    HICON image = request_shell_icon(icons, 0, extension, NULL, 0, false);
    if (!image) return fallback;
    int slot = store_list_icon(icons, 0, extension, image, NULL);
    return icon_index(icons, slot, large, fallback);
}
