// Search preferences use the same modeless dialog controls as Interface.
typedef struct {
    bool enabled, dark, created;
    DWORD size;
} DrillSearchSettingsInit;

static void search_settings_display_size(HWND edit, DWORD size) {
    WCHAR text[11];
    swprintf(text, ARRAYSIZE(text), L"%lu", size);
    SetWindowTextW(edit, text);
}

static DWORD search_settings_read_size(HWND edit) {
    WCHAR text[11];
    int length = GetWindowTextLengthW(edit);
    if (length <= 0 || length >= (int)ARRAYSIZE(text) ||
        GetWindowTextW(edit, text, ARRAYSIZE(text)) != length) return 0;
    DWORD size = 0;
    for (int i = 0; i < length; ++i) {
        if (text[i] < L'0' || text[i] > L'9') return 0;
        DWORD digit = (DWORD)(text[i] - L'0');
        if (size > (MAXDWORD - digit) / 10) return 0;
        size = size * 10 + digit;
    }
    return size;
}

static void search_settings_commit_size(HWND dialog) {
    HWND edit = GetDlgItem(dialog, PANEL_PAGE_SIZE);
    if (!IsWindowEnabled(edit)) return;
    DWORD size = search_settings_read_size(edit);
    DWORD current = (DWORD)SendMessageW(GetWindow(dialog, GW_OWNER), DRILL_WM_SET_PAGING,
                                        DRILL_PAGE_SIZE, (LPARAM)size);
    if (current) search_settings_display_size(edit, current);
}

static void search_settings_enable_size(HWND dialog, bool enabled) {
    EnableWindow(GetDlgItem(dialog, PANEL_PAGE_SIZE_LABEL), enabled);
    EnableWindow(GetDlgItem(dialog, PANEL_PAGE_SIZE), enabled);
}

static void search_settings_layout(HWND dialog) {
    panel_move(dialog, PANEL_PAGE_ENABLED, 10, 10, 198, 14);
    panel_move(dialog, PANEL_PAGE_SIZE_LABEL, 10, 33, 75, 12);
    panel_move(dialog, PANEL_PAGE_SIZE, 86, 30, 82, 16);
    panel_move(dialog, IDCANCEL, 165, 56, 50, 14);
}

static bool search_settings_controls(HWND dialog, const DrillSearchSettingsInit *initial) {
    if (!panel_control(dialog, PANEL_PAGE_ENABLED, L"BUTTON", L"&Limit results per page", WS_TABSTOP | BS_AUTOCHECKBOX) ||
        !panel_control(dialog, PANEL_PAGE_SIZE_LABEL, L"STATIC", L"Results per &page", 0) ||
        !panel_control(dialog, PANEL_PAGE_SIZE, L"EDIT", L"", WS_BORDER | WS_TABSTOP | ES_AUTOHSCROLL) ||
        !panel_control(dialog, IDCANCEL, L"BUTTON", L"Close", WS_TABSTOP)) return false;
    CheckDlgButton(dialog, PANEL_PAGE_ENABLED, initial->enabled ? BST_CHECKED : BST_UNCHECKED);
    search_settings_display_size(GetDlgItem(dialog, PANEL_PAGE_SIZE), initial->size);
    search_settings_enable_size(dialog, initial->enabled);
    return true;
}

static INT_PTR CALLBACK search_settings_proc(HWND dialog, UINT message, WPARAM wp, LPARAM lp) {
    switch (message) {
    case WM_INITDIALOG: {
        DrillSearchSettingsInit *initial = (DrillSearchSettingsInit *)lp;
        SetWindowTextW(dialog, L"Search");
        initial->created = search_settings_controls(dialog, initial);
        if (initial->created) {
            search_settings_layout(dialog);
            drill_panel_apply(dialog, initial->dark);
        }
        return TRUE;
    }
    case WM_SIZE:
        search_settings_layout(dialog);
        return FALSE;
    case WM_CTLCOLORDLG:
    case WM_CTLCOLORSTATIC:
    case WM_CTLCOLOREDIT:
        return panel_background(dialog, (HDC)wp);
    case WM_COMMAND: {
        int id = LOWORD(wp);
        if (id == IDCANCEL) {
            SendMessageW(dialog, WM_CLOSE, 0, 0);
        } else if (id == IDOK || (id == PANEL_PAGE_SIZE && HIWORD(wp) == EN_KILLFOCUS)) {
            search_settings_commit_size(dialog);
        } else if (id == PANEL_PAGE_ENABLED && HIWORD(wp) == BN_CLICKED) {
            bool enabled = IsDlgButtonChecked(dialog, PANEL_PAGE_ENABLED) == BST_CHECKED;
            search_settings_enable_size(dialog, enabled);
            SendMessageW(GetWindow(dialog, GW_OWNER), DRILL_WM_SET_PAGING, DRILL_PAGE_ENABLED, enabled);
        } else {
            return FALSE;
        }
        return TRUE;
    }
    case WM_CLOSE:
        search_settings_commit_size(dialog);
        DestroyWindow(dialog);
        return TRUE;
    case WM_NCDESTROY:
        SendMessageW(GetWindow(dialog, GW_OWNER), DRILL_WM_PANEL_CLOSED, (WPARAM)dialog, 0);
        break;
    }
    return FALSE;
}

static HWND drill_search_settings_show(HWND owner, HWND previous, bool enabled, DWORD size, bool dark) {
    if (panel_raise(previous)) return previous;
    DrillSearchSettingsInit initial = {enabled, dark, false, size};
    HWND dialog = panel_create(owner, true, 223, 78, search_settings_proc, (LPARAM)&initial);
    return panel_finish(dialog, initial.created);
}
