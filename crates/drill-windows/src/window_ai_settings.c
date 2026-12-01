// AI settings share the desktop's modeless dialog infrastructure.
#include "mcp_preference.h"

typedef struct {
    bool dark, created;
} DrillAiSettingsInit;

static void ai_settings_sync(HWND dialog) {
    CheckDlgButton(dialog, PANEL_MCP_ENABLED, drill_windows_mcp_enabled() ? BST_CHECKED : BST_UNCHECKED);
}

static void ai_settings_layout(HWND dialog) {
    panel_move(dialog, PANEL_MCP_ENABLED, 10, 10, 224, 14);
    panel_move(dialog, PANEL_MCP_DESCRIPTION, 10, 30, 224, 24);
    panel_move(dialog, IDCANCEL, 184, 60, 50, 14);
}

static INT_PTR CALLBACK ai_settings_proc(HWND dialog, UINT message, WPARAM wp, LPARAM lp) {
    switch (message) {
    case WM_INITDIALOG: {
        DrillAiSettingsInit *initial = (DrillAiSettingsInit *)lp;
        SetWindowTextW(dialog, L"AI");
        initial->created =
            panel_control(dialog, PANEL_MCP_ENABLED, L"BUTTON", L"Enable MCP server", WS_TABSTOP | BS_AUTOCHECKBOX) &&
            panel_control(dialog, PANEL_MCP_DESCRIPTION, L"STATIC",
                          L"Local MCP clients can search file and app names and paths by launching Drill with --mcp.", 0) &&
            panel_control(dialog, IDCANCEL, L"BUTTON", L"Close", WS_TABSTOP);
        if (initial->created) {
            ai_settings_sync(dialog);
            ai_settings_layout(dialog);
            drill_panel_apply(dialog, initial->dark);
        }
        return TRUE;
    }
    case WM_SIZE:
        ai_settings_layout(dialog);
        return FALSE;
    case WM_CTLCOLORDLG:
    case WM_CTLCOLORSTATIC:
        return panel_background(dialog, (HDC)wp);
    case WM_COMMAND:
        if (LOWORD(wp) == IDCANCEL) {
            SendMessageW(dialog, WM_CLOSE, 0, 0);
        } else if (LOWORD(wp) == PANEL_MCP_ENABLED && HIWORD(wp) == BN_CLICKED) {
            bool enabled = IsDlgButtonChecked(dialog, PANEL_MCP_ENABLED) == BST_CHECKED;
            if (drill_windows_set_mcp_enabled(enabled) != ERROR_SUCCESS) {
                ai_settings_sync(dialog);
                MessageBoxW(dialog, L"Could not save the MCP server preference.", L"Drill", MB_OK | MB_ICONERROR);
            }
        } else {
            return FALSE;
        }
        return TRUE;
    case WM_CLOSE:
        DestroyWindow(dialog);
        return TRUE;
    case WM_NCDESTROY:
        SendMessageW(GetWindow(dialog, GW_OWNER), DRILL_WM_PANEL_CLOSED, (WPARAM)dialog, 0);
        break;
    }
    return FALSE;
}

static HWND drill_ai_settings_show(HWND owner, HWND previous, bool dark) {
    if (panel_raise(previous)) {
        ai_settings_sync(previous);
        return previous;
    }
    DrillAiSettingsInit initial = {dark, false};
    HWND dialog = panel_create(owner, true, 244, 82, ai_settings_proc, (LPARAM)&initial);
    return panel_finish(dialog, initial.created);
}
