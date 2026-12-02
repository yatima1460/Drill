#ifndef DRILL_WINDOW_ACTIONS_H
#define DRILL_WINDOW_ACTIONS_H
#include <windows.h>
#include "../../drill-desktop/include/DrillDesktop.h"

/* Windows SDK dwmapi.h defines DWMWA_USE_IMMERSIVE_DARK_MODE as 20.
 * Older MinGW-w64 headers omit the name. Unsupported Windows versions
 * simply reject this optional title-bar appearance attribute. */
enum { DRILL_DWM_DARK_TITLE = 20 };

#define DRILL_WM_PREFERENCES  (WM_APP + 41)
#define DRILL_WM_SET_PREF     (WM_APP + 42)
#define DRILL_WM_PANEL_CLOSED (WM_APP + 43)
#define DRILL_WM_SET_PAGING   (WM_APP + 44)

enum { DRILL_PAGE_ENABLED, DRILL_PAGE_SIZE };

typedef struct DrillWinActions DrillWinActions;
DrillWinActions *drill_win_actions_create(HWND owner, DrillModel *model, HWND table, HWND tree);
void drill_win_actions_destroy(DrillWinActions *actions);
void drill_win_show_panel(DrillWinActions *actions, bool settings);
void drill_win_show_search_settings(DrillWinActions *actions);
void drill_win_show_ai_settings(DrillWinActions *actions);
DWORD drill_win_set_paging(DrillWinActions *actions, unsigned key, DWORD value);
void drill_win_open(DrillWinActions *actions, uint64_t id);
void drill_win_copy_path(DrillWinActions *actions, uint64_t id);
void drill_win_context(DrillWinActions *actions, uint64_t id, POINT screen, bool apps);
int drill_win_icon(DrillWinActions *actions, uint64_t id, bool large, bool painting);
int drill_win_folder_icon(const DrillWinActions *actions);
bool drill_win_highlight(const DrillWinActions *actions);
bool drill_win_monospace(const DrillWinActions *actions);
void drill_win_reset_icons(DrillWinActions *actions);
void drill_win_prepare_icons(DrillWinActions *actions, bool grid);
bool drill_win_dark(const DrillWinActions *actions);
void drill_win_refresh_theme(DrillWinActions *actions);
void drill_win_set_preference(DrillWinActions *actions, unsigned key, unsigned value);
void drill_win_panel_closed(DrillWinActions *actions, HWND panel);
bool drill_win_dialog_message(DrillWinActions *actions, MSG *message);
#endif
