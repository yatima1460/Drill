// Runs the shipping executable on a controlled desktop. Mouse, keyboard and
// clipboard operations use the same controls and shortcuts as a human user.
#define COBJMACROS
#ifndef UNICODE
#define UNICODE
#endif
#include <windows.h>
#include <commctrl.h>
#include <oleacc.h>
#include <stdbool.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <wchar.h>
#include "../src/adapters.h"
#include "../src/window_icon_slots.h"

static const char *stage = "startup";
static bool use_msaa = true;
static const WCHAR bridge_marker[] = L"DRILL_WINE_BUNDLE_PIPE";
static HANDLE bridge_input, bridge_output;
static PROCESS_INFORMATION app;
static HWND window, edit, combo, list, header, status;
static WCHAR root[MAX_PATH];
static const WCHAR *const files[] = {
    L"win-native-a-\U0001F9EA.txt", L"win-native-z.txt", L"win-native-m.exe", L"opened.marker", L"green test icon.exe"
};
static WCHAR paths[ARRAYSIZE(files)][MAX_PATH];
static WCHAR tree_folders[2][MAX_PATH], tree_files[2][MAX_PATH];
static WCHAR thumbnail_paths[4][MAX_PATH];

static void fail(const char *message) {
    fprintf(stderr, "Native window test failed during %s: %s (Win32 error %lu)\n", stage, message, GetLastError());
    exit(1);
}
#define REQUIRE(test) do { if (!(test)) fail(#test); } while (0)

typedef struct {
    const WCHAR *subkey, *name;
    DWORD type, bytes;
    BYTE *data;
} SavedValue;
static SavedValue saved_values[8];
static size_t saved_count;

// Run the shipping app through its actual per-user registry preferences and
// restore the original type, bytes, or absence even if an assertion fails.
static void preserve_value(const WCHAR *subkey, const WCHAR *name) {
    REQUIRE(saved_count < ARRAYSIZE(saved_values));
    SavedValue *value = &saved_values[saved_count];
    value->subkey = subkey;
    value->name = name;
    HKEY key = NULL;
    LSTATUS result = RegOpenKeyExW(HKEY_CURRENT_USER, subkey, 0, KEY_QUERY_VALUE, &key);
    if (result == ERROR_SUCCESS) {
        result = RegQueryValueExW(key, name, NULL, &value->type, NULL, &value->bytes);
        if (result == ERROR_SUCCESS) {
            value->data = calloc(value->bytes ? value->bytes : 1, 1);
            REQUIRE(value->data);
            result = RegQueryValueExW(key, name, NULL, &value->type, value->data, &value->bytes);
        }
        RegCloseKey(key);
    }
    REQUIRE(result == ERROR_SUCCESS || result == ERROR_FILE_NOT_FOUND || result == ERROR_PATH_NOT_FOUND);
    ++saved_count;
}

static void clean_up(void) {
    if (app.hProcess) {
        if (WaitForSingleObject(app.hProcess, 0) == WAIT_TIMEOUT) {
            TerminateProcess(app.hProcess, 1);
            WaitForSingleObject(app.hProcess, 5000);
        }
        CloseHandle(app.hProcess);
    }
    for (size_t i = 0; i < saved_count; ++i) {
        SavedValue *value = &saved_values[i];
        if (value->data) {
            RegSetKeyValueW(HKEY_CURRENT_USER, value->subkey, value->name, value->type, value->data, value->bytes);
            free(value->data);
        } else {
            RegDeleteKeyValueW(HKEY_CURRENT_USER, value->subkey, value->name);
        }
    }
    for (unsigned i = 0; i < ARRAYSIZE(files); ++i) {
        if (*paths[i]) DeleteFileW(paths[i]);
    }
    for (unsigned i = 0; i < ARRAYSIZE(tree_folders); ++i) {
        if (*tree_files[i]) DeleteFileW(tree_files[i]);
        if (*tree_folders[i]) RemoveDirectoryW(tree_folders[i]);
    }
    for (unsigned i = 0; i < ARRAYSIZE(thumbnail_paths); ++i)
        if (*thumbnail_paths[i]) DeleteFileW(thumbnail_paths[i]);
    if (*root) RemoveDirectoryW(root);
}

static void create_file(const WCHAR *path) {
    HANDLE file = CreateFileW(path, GENERIC_WRITE, 0, NULL, CREATE_NEW, FILE_ATTRIBUTE_NORMAL, NULL);
    REQUIRE(file != INVALID_HANDLE_VALUE);
    CloseHandle(file);
}

static void fixture(void) {
    WCHAR helper[MAX_PATH];
    DWORD length = GetModuleFileNameW(NULL, helper, ARRAYSIZE(helper));
    REQUIRE(length && length < ARRAYSIZE(helper));
    WCHAR *base = wcsrchr(helper, L'\\');
    static const WCHAR helper_name[] = L"drill-launch-fixture.exe";
    REQUIRE(base && (size_t)(base + 1 - helper) + ARRAYSIZE(helper_name) <= ARRAYSIZE(helper));
    memcpy(base + 1, helper_name, sizeof(helper_name));

    WCHAR temp[MAX_PATH], candidate[MAX_PATH];
    DWORD n = GetTempPathW(ARRAYSIZE(temp), temp);
    REQUIRE(n && n < ARRAYSIZE(temp));
    // Only clean up a directory that this invocation successfully created.
    int chars = swprintf(candidate, ARRAYSIZE(candidate), L"%lsDrill controls %lu-%llu", temp,
                         GetCurrentProcessId(), (unsigned long long)GetTickCount64());
    REQUIRE(chars > 0 && (size_t)chars < ARRAYSIZE(candidate));
    REQUIRE(CreateDirectoryW(candidate, NULL));
    lstrcpyW(root, candidate);
    for (unsigned i = 0; i < ARRAYSIZE(files); ++i) {
        chars = swprintf(paths[i], MAX_PATH, L"%ls\\%ls", root, files[i]);
        REQUIRE(chars > 0 && chars < MAX_PATH);
    }
    create_file(paths[1]);
    create_file(paths[0]);
    if (!CopyFileW(helper, paths[2], TRUE)) fail("could not copy the sibling drill-launch-fixture.exe");
    REQUIRE(CopyFileW(L"tools\\exe-icon-wasm\\tests\\fixtures\\icon-pe32.exe", paths[4], TRUE));
}

// The host wrapper gives this driver the protocol streams for its final
// bundle test. Keep them out of the standard handles of the ordinary app and
// the GUI fixture it launches during the shell-action test.
static void reserve_bridge(void) {
    WCHAR enabled[2];
    REQUIRE(GetEnvironmentVariableW(bridge_marker, enabled, ARRAYSIZE(enabled)) == 1 && enabled[0] == L'1');
    bridge_input = GetStdHandle(STD_INPUT_HANDLE);
    bridge_output = GetStdHandle(STD_OUTPUT_HANDLE);
    REQUIRE(bridge_input && bridge_output && bridge_output != GetStdHandle(STD_ERROR_HANDLE));
    REQUIRE(SetHandleInformation(bridge_input, HANDLE_FLAG_INHERIT, 0));
    REQUIRE(SetHandleInformation(bridge_output, HANDLE_FLAG_INHERIT, 0));
    REQUIRE(SetEnvironmentVariableW(bridge_marker, NULL));
    REQUIRE(SetStdHandle(STD_INPUT_HANDLE, NULL));
    REQUIRE(SetStdHandle(STD_OUTPUT_HANDLE, GetStdHandle(STD_ERROR_HANDLE)));
}

static HANDLE inherited_stream(HANDLE stream) {
    HANDLE copy = NULL;
    REQUIRE(DuplicateHandle(GetCurrentProcess(), stream, GetCurrentProcess(),
                            &copy, 0, TRUE, DUPLICATE_SAME_ACCESS));
    return copy;
}

static void launch(const WCHAR *path, const WCHAR *directory, bool with_bridge) {
    WCHAR executable[MAX_PATH], command[2 * MAX_PATH + 32];
    DWORD n = GetFullPathNameW(path, ARRAYSIZE(executable), executable, NULL);
    REQUIRE(n && n < ARRAYSIZE(executable));
    int chars = swprintf(command, ARRAYSIZE(command), L"\"%ls\" --root \"%ls\"", executable, directory);
    REQUIRE(chars > 0 && (size_t)chars < ARRAYSIZE(command));
    STARTUPINFOW startup = {0};
    startup.cb = sizeof(startup);
    REQUIRE(!app.hProcess);
    if (with_bridge) {
        startup.dwFlags = STARTF_USESTDHANDLES;
        startup.hStdInput = inherited_stream(bridge_input);
        startup.hStdOutput = inherited_stream(bridge_output);
        startup.hStdError = inherited_stream(GetStdHandle(STD_ERROR_HANDLE));
        REQUIRE(SetEnvironmentVariableW(bridge_marker, L"1"));
    }
    BOOL created = CreateProcessW(executable, command, NULL, NULL, with_bridge, 0, NULL, NULL, &startup, &app);
    if (with_bridge) {
        REQUIRE(SetEnvironmentVariableW(bridge_marker, NULL));
        CloseHandle(startup.hStdInput);
        CloseHandle(startup.hStdOutput);
        CloseHandle(startup.hStdError);
    }
    REQUIRE(created);
    CloseHandle(app.hThread);
}

static bool retry(ULONGLONG deadline) {
    DWORD exit_code;
    REQUIRE(GetExitCodeProcess(app.hProcess, &exit_code));
    if (exit_code != STILL_ACTIVE) {
        fprintf(stderr, "Drill exited with %lu\n", exit_code);
        fail("unexpected application exit");
    }
    Sleep(20);
    return GetTickCount64() < deadline;
}

typedef struct {
    const WCHAR *class_name;
    const WCHAR *title;
    HWND result;
} WindowSearch;

static BOOL CALLBACK match_window(HWND hwnd, LPARAM parameter) {
    WindowSearch *search = (WindowSearch *)parameter;
    WCHAR name[64], title[64];
    DWORD process = 0;
    GetWindowThreadProcessId(hwnd, &process);
    if (process != app.dwProcessId || !IsWindowVisible(hwnd)) return TRUE;
    if (GetClassNameW(hwnd, name, ARRAYSIZE(name)) && wcscmp(name, search->class_name) == 0 &&
        GetWindowTextW(hwnd, title, ARRAYSIZE(title)) && wcscmp(title, search->title) == 0) {
        search->result = hwnd;
        return FALSE;
    }
    return TRUE;
}

static HWND find_window(const WCHAR *class_name, const WCHAR *title) {
    ULONGLONG deadline = GetTickCount64() + 20000;
    WindowSearch search = {class_name, title, NULL};
    do {
        EnumWindows(match_window, (LPARAM)&search);
        if (search.result) return search.result;
    } while (retry(deadline));
    fwprintf(stderr, L"Missing window '%ls' (%ls)\n", title, class_name);
    fail("window did not appear");
    return NULL;
}

static HWND control(HWND parent, int id, const WCHAR *expected) {
    HWND child = GetDlgItem(parent, id);
    WCHAR actual[64];
    REQUIRE(child && GetClassNameW(child, actual, ARRAYSIZE(actual)));
    REQUIRE(_wcsicmp(actual, expected) == 0);
    return child;
}

static LRESULT message(HWND target, UINT id, WPARAM w, LPARAM l) {
    DWORD_PTR result = 0;
    if (!SendMessageTimeoutW(target, id, w, l, SMTO_ABORTIFHUNG | SMTO_BLOCK, 3000, &result)) {
        DWORD error = GetLastError();
        char details[96];
        snprintf(details, sizeof(details), "SendMessageTimeoutW failed for message 0x%04x on window %p",
                 id, (void *)target);
        SetLastError(error);
        fail(details);
    }
    return (LRESULT)result;
}

static void expect_text(HWND target, const WCHAR *text) {
    WCHAR actual[2 * MAX_PATH];
    ULONGLONG deadline = GetTickCount64() + 5000;
    do {
        message(target, WM_GETTEXT, ARRAYSIZE(actual), (LPARAM)actual);
        if (wcscmp(actual, text) == 0) return;
    } while (retry(deadline));
    fwprintf(stderr, L"Expected '%ls', read '%ls'\n", text, actual);
    fail("unexpected control text");
}

static void results(int count) {
    ULONGLONG deadline = GetTickCount64() + 15000;
    WCHAR label[256], expected[64];
    swprintf(expected, ARRAYSIZE(expected), L"%d %ls", count, count == 1 ? L"result" : L"results");
    do {
        message(status, WM_GETTEXT, ARRAYSIZE(label), (LPARAM)label);
        if (message(list, LVM_GETITEMCOUNT, 0, 0) == count && wcscmp(label, expected) == 0 &&
            !IsWindowEnabled(GetDlgItem(window, 105))) return;
    } while (retry(deadline));
    fwprintf(stderr, L"Expected %d results, found %lld; status '%ls'\n",
             count, (long long)message(list, LVM_GETITEMCOUNT, 0, 0), label);
    fail("search did not finish");
}

static void selected(int index) {
    ULONGLONG deadline = GetTickCount64() + 5000;
    do {
        if (message(list, LVM_GETNEXTITEM, (WPARAM)-1, LVNI_SELECTED) == index) return;
    } while (retry(deadline));
    fail("unexpected selected row");
}

static void activate_main(void) {
    ULONGLONG deadline = GetTickCount64() + 5000;
    HWND foreground;
    while ((foreground = GetForegroundWindow()) != window) {
        SetForegroundWindow(window);
        if (!retry(deadline)) {
            WCHAR title[96] = {0};
            GetWindowTextW(foreground, title, ARRAYSIZE(title));
            fprintf(stderr, "Foreground window %p '%ls'; expected Drill window %p\n",
                    (void *)foreground, title, (void *)window);
            fail("Drill did not regain the foreground");
        }
    }
}

static void wait_for_focus(HWND expected) {
    GUITHREADINFO focus = {0};
    focus.cbSize = sizeof(focus);
    ULONGLONG deadline = GetTickCount64() + 5000;
    do {
        REQUIRE(GetGUIThreadInfo(app.dwThreadId, &focus));
        if (focus.hwndFocus == expected) return;
    } while (retry(deadline));
    fprintf(stderr, "Expected focus on control %d; focused control %d, active window %p, capture %p\n",
            GetDlgCtrlID(expected), GetDlgCtrlID(focus.hwndFocus),
            (void *)focus.hwndActive, (void *)focus.hwndCapture);
    fail("keyboard focus did not reach the expected control");
}

static void send_events(INPUT *events, UINT count) {
    // User32 can briefly report no foreground window during activation.
    // Retry an absent or stale handle, but fail immediately for another owner.
    ULONGLONG deadline = GetTickCount64() + 1000;
    HWND foreground;
    DWORD pid = 0;
    do {
        foreground = GetForegroundWindow();
        if (foreground && GetWindowThreadProcessId(foreground, &pid)) break;
        pid = 0;
    } while (retry(deadline));
    if (pid != app.dwProcessId) {
        fprintf(stderr, "Foreground window %p belongs to process %lu; expected Drill process %lu\n",
                (void *)foreground, pid, app.dwProcessId);
        fail("foreground was unavailable to receive input");
    }
    REQUIRE(SendInput(count, events, sizeof(INPUT)) == count);
}

static void click_point(HWND target, POINT point) {
    // An HWND becomes visible before an external window manager has finished
    // mapping or repositioning its surface. Keep the intended client point and
    // re-evaluate it on screen before sending any physical input.
    POINT client = point;
    REQUIRE(ScreenToClient(target, &client));
    ULONGLONG deadline = GetTickCount64() + 5000;
    HWND hit;
    for (;;) {
        point = client;
        REQUIRE(IsWindow(target) && ClientToScreen(target, &point));
        hit = WindowFromPoint(point);
        if (IsWindowVisible(target) && IsWindowEnabled(target) &&
            (hit == target || IsChild(target, hit))) break;
        if (!retry(deadline)) {
            WCHAR target_class[64] = {0}, hit_class[64] = {0}, hit_title[96] = {0};
            GetClassNameW(target, target_class, ARRAYSIZE(target_class));
            GetClassNameW(hit, hit_class, ARRAYSIZE(hit_class));
            GetWindowTextW(GetAncestor(hit, GA_ROOT), hit_title, ARRAYSIZE(hit_title));
            fprintf(stderr, "%s: target %p %ls id %d at (%ld,%ld); hit %p %ls id %d, top '%ls'\n",
                    stage, (void *)target, target_class, GetDlgCtrlID(target), point.x, point.y,
                    (void *)hit, hit_class, GetDlgCtrlID(hit), hit_title);
            fail("target did not receive the pointer hit test");
        }
    }
    // Submit the move and both buttons together so queued clicks on different
    // controls retain their own positions even when the application is busy.
    INPUT events[3] = {0};
    for (unsigned i = 0; i < ARRAYSIZE(events); ++i) events[i].type = INPUT_MOUSE;
    events[0].mi.dwFlags = MOUSEEVENTF_ABSOLUTE | MOUSEEVENTF_MOVE | MOUSEEVENTF_VIRTUALDESK;
    events[0].mi.dx = MulDiv(point.x - GetSystemMetrics(SM_XVIRTUALSCREEN), 65535,
                             GetSystemMetrics(SM_CXVIRTUALSCREEN) - 1);
    events[0].mi.dy = MulDiv(point.y - GetSystemMetrics(SM_YVIRTUALSCREEN), 65535,
                             GetSystemMetrics(SM_CYVIRTUALSCREEN) - 1);
    events[1].mi.dwFlags = MOUSEEVENTF_LEFTDOWN;
    events[2].mi.dwFlags = MOUSEEVENTF_LEFTUP;
    send_events(events, ARRAYSIZE(events));
}

static POINT near_left(HWND target) {
    RECT r;
    REQUIRE(GetWindowRect(target, &r));
    POINT point = {r.left + 12, (r.top + r.bottom) / 2};
    return point;
}

static void click(HWND target) {
    click_point(target, near_left(target));
}

static POINT first_row(void) {
    RECT bounds;
    REQUIRE(GetWindowRect(header, &bounds));
    POINT point = {bounds.left + 42, bounds.bottom + 8};
    return point;
}

static void accessible_first_row(const WCHAR *filename) {
    if (!use_msaa) return;
    IAccessible *owner = NULL;
    VARIANT child = {0}, role = {0};
    BSTR name = NULL, description = NULL;
    REQUIRE(AccessibleObjectFromPoint(first_row(), &owner, &child) == S_OK && owner);
    REQUIRE(IAccessible_get_accRole(owner, child, &role) == S_OK);
    REQUIRE(role.vt == VT_I4 && role.lVal == ROLE_SYSTEM_LISTITEM);
    REQUIRE(IAccessible_get_accName(owner, child, &name) == S_OK && name);
    REQUIRE(wcscmp(name, filename) == 0);
    REQUIRE(IAccessible_get_accDescription(owner, child, &description) == S_OK && description);
    REQUIRE(_wcsnicmp(description, root, wcslen(root)) == 0 && description[wcslen(root)] == L',');
    SysFreeString(description);
    SysFreeString(name);
    VariantClear(&role);
    VariantClear(&child);
    IAccessible_Release(owner);
}

static void key(WORD vk, bool ctrl) {
    INPUT events[4] = {0};
    UINT count = 0;
    if (ctrl) events[count++].ki.wVk = VK_CONTROL;
    events[count++].ki.wVk = vk;
    events[count].ki.wVk = vk;
    events[count++].ki.dwFlags = KEYEVENTF_KEYUP;
    if (ctrl) {
        events[count].ki.wVk = VK_CONTROL;
        events[count++].ki.dwFlags = KEYEVENTF_KEYUP;
    }
    for (UINT i = 0; i < count; ++i) {
        events[i].type = INPUT_KEYBOARD;
        WORD code = events[i].ki.wVk;
        if (code == VK_UP || code == VK_DOWN || code == VK_LEFT || code == VK_HOME || code == VK_END) {
            events[i].ki.dwFlags |= KEYEVENTF_EXTENDEDKEY;
        }
    }
    send_events(events, count);
}

static void type_text(const WCHAR *text) {
    for (; *text; ++text) {
        INPUT events[2] = {0};
        events[0].type = events[1].type = INPUT_KEYBOARD;
        events[0].ki.wScan = events[1].ki.wScan = *text;
        events[0].ki.dwFlags = KEYEVENTF_UNICODE;
        events[1].ki.dwFlags = KEYEVENTF_UNICODE | KEYEVENTF_KEYUP;
        send_events(events, ARRAYSIZE(events));
    }
}

static void copy_and_expect(const WCHAR *expected) {
    DWORD previous = GetClipboardSequenceNumber();
    key('C', true);
    ULONGLONG deadline = GetTickCount64() + 5000;
    do {
        if (GetClipboardSequenceNumber() != previous && OpenClipboard(NULL)) {
            HANDLE data = GetClipboardData(CF_UNICODETEXT);
            const WCHAR *value = data ? GlobalLock(data) : NULL;
            bool equal = value && _wcsicmp(value, expected) == 0;
            if (value) GlobalUnlock(data);
            CloseClipboard();
            if (equal) return;
        }
    } while (retry(deadline));
    fwprintf(stderr, L"Copy did not put '%ls' on the Unicode clipboard.\n", expected);
    fail("copy selection");
}

static void search_and_sort(void) {
    click(edit);
    type_text(L"win-native-");
    expect_text(edit, L"win-native-");
    results(3);
    REQUIRE(GetFileAttributesW(paths[3]) == INVALID_FILE_ATTRIBUTES);
    type_text(L"*.txt");
    expect_text(edit, L"win-native-*.txt");
    results(2);
    selected(-1);
    key(VK_DOWN, false);
    selected(0);
    key(VK_UP, false);
    selected(-1);

    click(header);
    click_point(list, first_row());
    selected(0);
    copy_and_expect(paths[0]);
    accessible_first_row(files[0]);
    // The same Unicode result must remain selected as its display index changes.
    click(header);
    selected(1);
    click_point(list, first_row());
    selected(0);
    copy_and_expect(paths[1]);
    accessible_first_row(files[1]);

    key('F', true);
    wait_for_focus(edit);
    DWORD selected_start = 0, selected_end = 0;
    message(edit, EM_GETSEL, (WPARAM)&selected_start, (LPARAM)&selected_end);
    REQUIRE(selected_start == 0 && selected_end == wcslen(L"win-native-*.txt"));
    message(edit, EM_SETSEL, 0, 10);
    copy_and_expect(L"win-native");
    key('A', true);
    key('V', true);
    expect_text(edit, L"win-native");
    results(3);
    selected(-1);
    key('Z', true);
    expect_text(edit, L"win-native-*.txt");
    results(2);
    key('Y', true);
    expect_text(edit, L"win-native");
    results(3);
}

static void select_view(int view) {
    static const WORD keys[] = {'T', 'G', 'L', 'R'};
    MENUBARINFO bounds = {0};
    bounds.cbSize = sizeof(bounds);
    bool have_geometry = GetMenuBarInfo(window, OBJID_MENU, 3, &bounds) && !IsRectEmpty(&bounds.rcBar);
    if (!have_geometry && !use_msaa) {
        // Wine may omit menu geometry for another process. Use the same
        // Win32 command ID as User32 delivers for menu activation.
        message(window, WM_COMMAND, (WPARAM)(0x4001 + MENU_TABLE + view), 0);
        return;
    }
    REQUIRE(have_geometry);
    POINT center = {(bounds.rcBar.left + bounds.rcBar.right) / 2,
                    (bounds.rcBar.top + bounds.rcBar.bottom) / 2};
    click_point(window, center);
    GUITHREADINFO thread = {0};
    thread.cbSize = sizeof(thread);
    ULONGLONG deadline = GetTickCount64() + 5000;
    do {
        REQUIRE(GetGUIThreadInfo(app.dwThreadId, &thread));
        if (thread.flags & GUI_INMENUMODE) break;
    } while (retry(deadline));
    REQUIRE(thread.flags & GUI_INMENUMODE);
    key(keys[view], false);
    do {
        REQUIRE(GetGUIThreadInfo(app.dwThreadId, &thread));
        if (!(thread.flags & GUI_INMENUMODE)) return;
    } while (retry(deadline));
    fail("View menu stayed open after selection");
}

static void test_result_views(void) {
    stage = "switching native result views";
    click_point(list, first_row());
    selected(0);
    copy_and_expect(paths[1]); // The previous test left the search in descending Name order.
    HWND tree = control(window, 107, WC_TREEVIEWW);
    REQUIRE(!IsWindowVisible(tree));
    select_view(1);
    REQUIRE(message(list, LVM_GETVIEW, 0, 0) == LV_VIEW_ICON);
    REQUIRE(message(list, LVM_GETIMAGELIST, LVSIL_NORMAL, 0));
    wait_for_focus(list);
    selected(0);
    copy_and_expect(paths[1]);

    select_view(2);
    REQUIRE(message(list, LVM_GETVIEW, 0, 0) == LV_VIEW_DETAILS && !IsWindowVisible(header));
    REQUIRE(message(list, LVM_GETCOLUMNWIDTH, 0, 0) > 0);
    REQUIRE(message(list, LVM_GETCOLUMNWIDTH, 1, 0) == 0);
    selected(0);
    copy_and_expect(paths[1]);

    select_view(3);
    REQUIRE(!IsWindowVisible(list) && IsWindowVisible(tree));
    wait_for_focus(tree);
    LRESULT item = message(tree, TVM_GETNEXTITEM, TVGN_CARET, 0);
    LRESULT parent = message(tree, TVM_GETNEXTITEM, TVGN_PARENT, item);
    REQUIRE(item && parent && message(tree, TVM_GETCOUNT, 0, 0) > 3);
    copy_and_expect(paths[1]);
    message(tree, TVM_EXPAND, TVE_COLLAPSE, parent);
    REQUIRE(!(message(tree, TVM_GETITEMSTATE, (WPARAM)parent, TVIS_EXPANDED) & TVIS_EXPANDED));
    REQUIRE(message(tree, TVM_GETNEXTITEM, TVGN_CARET, 0) == parent);
    select_view(0);
    selected(0);
    wait_for_focus(list);
    copy_and_expect(paths[1]);
    select_view(3);
    REQUIRE(message(tree, TVM_GETNEXTITEM, TVGN_CARET, 0) == parent);
    REQUIRE(!(message(tree, TVM_GETITEMSTATE, (WPARAM)parent, TVIS_EXPANDED) & TVIS_EXPANDED));
    key('F', true);
    wait_for_focus(edit);
    key(VK_DOWN, false);
    key(VK_UP, false);
    expect_text(edit, L"win-native");
    REQUIRE(!(message(tree, TVM_GETITEMSTATE, (WPARAM)parent, TVIS_EXPANDED) & TVIS_EXPANDED));
    wait_for_focus(edit);
    key(VK_TAB, false);
    wait_for_focus(combo);
    key(VK_TAB, false);
    wait_for_focus(tree);
    message(tree, TVM_EXPAND, TVE_EXPAND, parent);
    REQUIRE(message(tree, TVM_GETITEMSTATE, (WPARAM)parent, TVIS_EXPANDED) & TVIS_EXPANDED);
    REQUIRE(message(tree, TVM_GETNEXTITEM, TVGN_CARET, 0) == item);

    select_view(0);
    REQUIRE(IsWindowVisible(list) && IsWindowVisible(header) && !IsWindowVisible(tree));
    REQUIRE(message(list, LVM_GETCOLUMNWIDTH, 1, 0) > 0);
    wait_for_focus(list);
    selected(0);
    copy_and_expect(paths[1]);

    // Replacing a query in Tree clears the old selection and native hierarchy.
    select_view(3);
    click(edit);
    key('A', true);
    type_text(L"win-native-missing");
    results(0);
    REQUIRE(message(tree, TVM_GETCOUNT, 0, 0) == 0 &&
            message(tree, TVM_GETNEXTITEM, TVGN_CARET, 0) == 0);
    select_view(0);
    wait_for_focus(edit);
    key('A', true);
    type_text(L"win-native");
    results(3);
}

static LRESULT wait_tree_caret(HWND tree, LRESULT previous) {
    ULONGLONG deadline = GetTickCount64() + 5000;
    do {
        LRESULT caret = message(tree, TVM_GETNEXTITEM, TVGN_CARET, 0);
        if (caret && caret != previous) return caret;
    } while (retry(deadline));
    fail("expected another visible tree result");
    return 0;
}

static LRESULT require_expanded_child(HWND tree, LRESULT item) {
    REQUIRE(message(tree, TVM_GETITEMSTATE, (WPARAM)item, TVIS_EXPANDED) & TVIS_EXPANDED);
    LRESULT child = message(tree, TVM_GETNEXTITEM, TVGN_CHILD, item);
    REQUIRE(child);
    return child;
}

static void require_fresh_branches_open(HWND tree) {
    LRESULT item = message(tree, TVM_GETNEXTITEM, TVGN_ROOT, 0);
    REQUIRE(item);
    for (;;) {
        LRESULT child = require_expanded_child(tree, item);
        LRESULT sibling = message(tree, TVM_GETNEXTITEM, TVGN_NEXT, child);
        if (sibling) {
            REQUIRE(message(tree, TVM_GETITEMSTATE, (WPARAM)child, TVIS_EXPANDED) & TVIS_EXPANDED);
            REQUIRE(message(tree, TVM_GETITEMSTATE, (WPARAM)sibling, TVIS_EXPANDED) & TVIS_EXPANDED);
            return;
        }
        item = child;
    }
}

static LRESULT require_open_matching_folder(HWND tree) {
    LRESULT item = message(tree, TVM_GETNEXTITEM, TVGN_ROOT, 0);
    REQUIRE(item);
    for (;;) {
        LRESULT child = require_expanded_child(tree, item);
        REQUIRE(!message(tree, TVM_GETNEXTITEM, TVGN_NEXT, child));
        if (!message(tree, TVM_GETNEXTITEM, TVGN_CHILD, child)) return item;
        item = child;
    }
}

static void test_tree_disclosure(void) {
    stage = "opening fresh branches and preserving a selected child under a matching folder";
    for (unsigned i = 0; i < ARRAYSIZE(tree_folders); ++i) {
        int n = swprintf(tree_folders[i], MAX_PATH, L"%ls\\Tree Branch %lc", root, (WCHAR)(L'A' + i));
        REQUIRE(n > 0 && n < MAX_PATH && CreateDirectoryW(tree_folders[i], NULL));
        n = swprintf(tree_files[i], MAX_PATH, L"%ls\\view-probe-leaf-%lc.txt",
                     tree_folders[i], (WCHAR)(L'a' + i));
        REQUIRE(n > 0 && n < MAX_PATH);
        create_file(tree_files[i]);
    }

    HWND tree = control(window, 107, WC_TREEVIEWW);
    click(edit);
    key('A', true);
    type_text(L"view-probe-leaf");
    expect_text(edit, L"view-probe-leaf");
    results(2);
    select_view(3);
    wait_for_focus(edit);
    REQUIRE(!message(tree, TVM_GETNEXTITEM, TVGN_CARET, 0));
    stage = "checking default expansion of fresh tree branches";
    require_fresh_branches_open(tree);
    stage = "moving to the first result under a fresh tree branch";
    key(VK_DOWN, false);
    LRESULT first = wait_tree_caret(tree, 0);
    stage = "moving to the second result under a fresh tree branch";
    key(VK_DOWN, false);
    LRESULT second = wait_tree_caret(tree, first);
    LRESULT first_parent = message(tree, TVM_GETNEXTITEM, TVGN_PARENT, first);
    LRESULT second_parent = message(tree, TVM_GETNEXTITEM, TVGN_PARENT, second);
    REQUIRE(first_parent && second_parent && first_parent != second_parent);
    REQUIRE(message(tree, TVM_GETITEMSTATE, (WPARAM)first_parent, TVIS_EXPANDED) & TVIS_EXPANDED);
    REQUIRE(message(tree, TVM_GETITEMSTATE, (WPARAM)second_parent, TVIS_EXPANDED) & TVIS_EXPANDED);

    stage = "replacing the tree query with matching folder and child";
    static const WCHAR matching_query[] = L"regex:^(Tree Branch A|view-probe-leaf-a\\.txt)$";
    wait_for_focus(edit);
    key('A', true);
    type_text(matching_query);
    // Both queries return two rows. Wait for the new text and confirm the
    // old caret and fork are gone before interpreting the new tree.
    expect_text(edit, matching_query);
    results(2);
    REQUIRE(!message(tree, TVM_GETNEXTITEM, TVGN_CARET, 0));
    LRESULT expected_folder = require_open_matching_folder(tree);
    stage = "moving to the matching tree folder";
    key(VK_DOWN, false);
    LRESULT folder = wait_tree_caret(tree, 0);
    REQUIRE(folder == expected_folder);
    wait_for_focus(edit);
    stage = "moving to the selected child of the matching tree folder";
    key(VK_DOWN, false);
    LRESULT child = wait_tree_caret(tree, folder);
    REQUIRE(message(tree, TVM_GETNEXTITEM, TVGN_PARENT, child) == folder);
    REQUIRE(message(tree, TVM_EXPAND, TVE_COLLAPSE, folder));
    REQUIRE(message(tree, TVM_GETNEXTITEM, TVGN_CARET, 0) == folder);

    key(VK_TAB, false);
    wait_for_focus(combo);
    key(VK_TAB, false);
    wait_for_focus(tree);
    DWORD previous_clipboard = GetClipboardSequenceNumber();
    key('C', true);
    Sleep(200); // Give the accelerator and any clipboard update time to run.
    REQUIRE(GetClipboardSequenceNumber() == previous_clipboard);

    select_view(0);
    wait_for_focus(list);
    copy_and_expect(tree_files[0]);
    select_view(3);
    wait_for_focus(tree);
    REQUIRE(message(tree, TVM_GETNEXTITEM, TVGN_CARET, 0) == folder);
    REQUIRE(!(message(tree, TVM_GETITEMSTATE, (WPARAM)folder, TVIS_EXPANDED) & TVIS_EXPANDED));
    REQUIRE(message(tree, TVM_EXPAND, TVE_EXPAND, folder));
    REQUIRE(message(tree, TVM_GETNEXTITEM, TVGN_CARET, 0) == child);
    copy_and_expect(tree_files[0]);

    for (unsigned i = 0; i < ARRAYSIZE(tree_folders); ++i) {
        REQUIRE(DeleteFileW(tree_files[i]) && RemoveDirectoryW(tree_folders[i]));
        tree_files[i][0] = tree_folders[i][0] = 0;
    }
    select_view(0);
    click(edit);
    key('A', true);
    type_text(L"win-native");
    results(3);
}

// Each copy of the fixture app appends one byte. Concurrent activations must be
// visible independently, including ones which start after a shortcut returns.
static DWORD launches(void) {
    WIN32_FILE_ATTRIBUTE_DATA attr;
    if (!GetFileAttributesExW(paths[3], GetFileExInfoStandard, &attr)) {
        REQUIRE(GetLastError() == ERROR_FILE_NOT_FOUND);
        return 0;
    }
    REQUIRE(attr.nFileSizeHigh == 0);
    return attr.nFileSizeLow;
}

static void wait_for_launches(DWORD expected) {
    ULONGLONG deadline = GetTickCount64() + 10000;
    DWORD actual;
    do {
        actual = launches();
        if (actual == expected) return;
    } while (actual < expected && retry(deadline));
    fprintf(stderr, "Expected %lu fixture launches, observed %lu\n", expected, actual);
    fail("unexpected number of fixture launches");
}

static void choose_mode(int index) {
    activate_main();
    // Tab from Search to the native selector. Arrow keys commit a selection
    // while the list is closed, so no window-manager popup grab is involved.
    key('F', true);
    wait_for_focus(edit);
    key(VK_TAB, false);
    wait_for_focus(combo);
    REQUIRE(!message(combo, CB_GETDROPPEDSTATE, 0, 0));
    REQUIRE(message(combo, CB_GETCURSEL, 0, 0) == 1 - index);
    key(index == 0 ? VK_UP : VK_DOWN, false);
    ULONGLONG deadline = GetTickCount64() + 5000;
    LRESULT actual;
    do {
        actual = message(combo, CB_GETCURSEL, 0, 0);
        if (actual == index) return;
    } while (retry(deadline));
    fprintf(stderr, "Expected search mode index %d, observed %lld\n", index, (long long)actual);
    fail("search mode did not change");
}

static void filter_and_launch(void) {
    stage = "switching search to Apps";
    choose_mode(1);
    results(1);
    click_point(list, first_row());
    selected(0);
    copy_and_expect(paths[2]);
    REQUIRE(GetFileAttributesW(paths[3]) == INVALID_FILE_ATTRIBUTES);
    stage = "opening the selected application with held Enter";
    // Submit a complete held Enter, including repeated key-downs and the final
    // release, before the launched console can become the keyboard target.
    INPUT enter[4] = {0};
    for (unsigned i = 0; i < ARRAYSIZE(enter); ++i) {
        enter[i].type = INPUT_KEYBOARD;
        enter[i].ki.wVk = VK_RETURN;
    }
    enter[3].ki.dwFlags = KEYEVENTF_KEYUP;
    send_events(enter, ARRAYSIZE(enter));
    wait_for_launches(1);
    activate_main();
    selected(0);
    stage = "opening the selected application with Ctrl+O";
    key('O', true);
    wait_for_launches(2);

    stage = "switching search to Files after launch";
    choose_mode(0);
    results(3);
    selected(-1);
    click(edit);
    key('A', true);
    type_text(L"win-native-missing");
    expect_text(edit, L"win-native-missing");
    results(0);
    key('A', true);
    key(VK_BACK, false);
    expect_text(edit, L"");
    results(5);
}

static HWND open_settings(void) {
    if (use_msaa) {
        activate_main();
        key(VK_OEM_COMMA, true);
    } else {
        message(window, WM_COMMAND, FIRST_DRILL_COMMAND + MENU_INTERFACE, 0);
    }
    HWND panel = find_window(L"#32770", L"Interface");
    REQUIRE(GetWindow(panel, GW_OWNER) == window);
    return panel;
}

static void close_panel(HWND panel) {
    HWND close = control(panel, IDCANCEL, L"Button");
    if (use_msaa) click(close);
    else REQUIRE(PostMessageW(panel, WM_COMMAND, IDCANCEL, 0));
    ULONGLONG deadline = GetTickCount64() + 5000;
    while (IsWindow(panel)) REQUIRE(retry(deadline));
    REQUIRE(IsWindowVisible(window));
}

typedef struct {
    COLORREF pixels[9 * 9];
} IconSample;

// Read the displayed image slot from the unselected first row. Leave the
// header, image edges and filename outside the sample.
static IconSample sample_icon(void) {
    RECT heading;
    REQUIRE(GetWindowRect(header, &heading));
    POINT origin = {heading.left, heading.bottom};
    REQUIRE(ScreenToClient(list, &origin));
    int side = MulDiv(32, (int)GetDpiForWindow(list), 96);
    REQUIRE(side > 0);
    HDC dc = GetDC(list);
    REQUIRE(dc);
    IconSample sample;
    for (int y = 1; y <= 9; ++y) {
        for (int x = 1; x <= 9; ++x) {
            COLORREF pixel = GetPixel(dc, origin.x + side * x / 10, origin.y + side * y / 10);
            REQUIRE(pixel != CLR_INVALID);
            sample.pixels[9 * (y - 1) + x - 1] = pixel;
        }
    }
    ReleaseDC(list, dc);
    return sample;
}

// Poll several rendered frames while asynchronous decoding or a preference
// change repaints the table. A stock icon must also have visible detail.
static IconSample expect_icon(COLORREF fixture_color, bool embedded) {
    ULONGLONG deadline = GetTickCount64() + 12000;
    unsigned stable = 0, colored, different;
    IconSample sample;
    do {
        sample = sample_icon();
        different = colored = 0;
        for (unsigned i = 0; i < ARRAYSIZE(sample.pixels); ++i) {
            if (sample.pixels[i] != sample.pixels[0]) ++different;
            unsigned x = i % 9, y = i / 9;
            if ((x == 2 || x == 4 || x == 6) && (y == 2 || y == 4 || y == 6) &&
                sample.pixels[i] == fixture_color) ++colored;
        }
        if (embedded ? colored == 9 : colored == 0 && different >= 3) {
            if (++stable == 5) return sample;
        } else {
            stable = 0;
        }
    } while (retry(deadline));
    fprintf(stderr, "Expected %s icon (COLORREF %08lx), saw center %08lx, %u/9 matching samples and %u varied pixels.\n",
            embedded ? "embedded" : "fallback", fixture_color, sample.pixels[40], colored, different);
    fail("list-view icon pixels");
    return (IconSample){0};
}

static void search_fixture(const WCHAR *query, int count) {
    key('F', true);
    wait_for_focus(edit);
    key('A', true);
    type_text(query);
    expect_text(edit, query);
    results(count);
    selected(-1);
}

static RECT first_icon_rect(void) {
    // LVM_GETITEMRECT is a private control message. Its rectangle belongs
    // in the address space of the child process that owns the list view.
    RECT rect = {LVIR_ICON, 0, 0, 0};
    void *remote = VirtualAllocEx(app.hProcess, NULL, sizeof(rect), MEM_RESERVE | MEM_COMMIT, PAGE_READWRITE);
    REQUIRE(remote);
    REQUIRE(WriteProcessMemory(app.hProcess, remote, &rect, sizeof(rect), NULL));
    REQUIRE(message(list, LVM_GETITEMRECT, 0, (LPARAM)remote));
    REQUIRE(ReadProcessMemory(app.hProcess, remote, &rect, sizeof(rect), NULL));
    REQUIRE(VirtualFreeEx(app.hProcess, remote, 0, MEM_RELEASE));
    return rect;
}

static bool near_color(COLORREF pixel, COLORREF expected, int tolerance) {
    return pixel != CLR_INVALID &&
           abs(GetRValue(pixel) - GetRValue(expected)) <= tolerance &&
           abs(GetGValue(pixel) - GetGValue(expected)) <= tolerance &&
           abs(GetBValue(pixel) - GetBValue(expected)) <= tolerance;
}

static void expect_thumbnail_pixels(int logical_side, COLORREF left, COLORREF right,
                                    bool portrait, bool half_alpha, int tolerance) {
    RECT rect = first_icon_rect();
    int width = rect.right - rect.left, height = rect.bottom - rect.top;
    int side = MulDiv(logical_side, (int)GetDpiForWindow(list), 96);
    if (width < side || height < side) {
        fprintf(stderr, "Thumbnail bounds (%ld,%ld,%ld,%ld) are smaller than the %d-pixel artwork.\n",
                rect.left, rect.top, rect.right, rect.bottom, side);
        fail("thumbnail dimensions");
    }
    ULONGLONG deadline = GetTickCount64() + 12000;
    unsigned stable = 0;
    COLORREF center, before, after, above, below, background, translucent;
    do {
        HDC dc = GetDC(list);
        REQUIRE(dc);
        int x = rect.left + width / 2, y = rect.top + height / 2;
        // Native ListView can include tile padding in LVIR_ICON. Place the
        // probes relative to the artwork size inside that rectangle.
        int offset = side / 3;
        center = GetPixel(dc, x, y);
        before = GetPixel(dc, x - offset, y);
        after = GetPixel(dc, x + offset, y);
        above = GetPixel(dc, x, y - offset);
        below = GetPixel(dc, x, y + offset);
        background = GetPixel(dc, x - offset, y - offset);
        translucent = GetPixel(dc, x, y + side * 3 / 16);
        ReleaseDC(list, dc);
        bool alpha_matches = !half_alpha ||
            (abs(2 * GetRValue(translucent) - GetRValue(left) - GetRValue(background)) <= 4 &&
             abs(2 * GetGValue(translucent) - GetGValue(left) - GetGValue(background)) <= 4 &&
             abs(2 * GetBValue(translucent) - GetBValue(left) - GetBValue(background)) <= 4);
        // The two halves of the JPEG meet at the center. Check the solid
        // areas away from the seam while still sampling the opaque PNG center.
        bool artwork_matches = portrait ?
            near_color(center, left, tolerance) && near_color(above, left, tolerance) &&
            near_color(below, left, tolerance) && before == background && after == background :
            (left != right || near_color(center, left, tolerance)) &&
            near_color(before, left, tolerance) && near_color(after, right, tolerance) &&
            above == background && below == background;
        if (background != CLR_INVALID && !near_color(background, left, tolerance) &&
            !near_color(background, right, tolerance) && artwork_matches &&
            alpha_matches) {
            if (++stable == 3) return;
        } else {
            stable = 0;
        }
    } while (retry(deadline));
    RECT final = first_icon_rect();
    fprintf(stderr, "Thumbnail bounds (%ld,%ld,%ld,%ld), final (%ld,%ld,%ld,%ld), DPI side %d.\n",
            rect.left, rect.top, rect.right, rect.bottom, final.left, final.top, final.right, final.bottom, side);
    fprintf(stderr, "COLORREF expected left %08lx and right %08lx; center %08lx, left %08lx, right %08lx, above %08lx, "
            "below %08lx, background %08lx, translucent %08lx.\n",
            left, right, center, before, after, above, below, background, translucent);
    fail("thumbnail artwork and transparent aspect-fit padding");
}

static void check_grid_repaints(int limit, bool available) {
    stage = available ? "checking available thumbnails in repeated 4K paints" :
                        "checking unavailable thumbnails in repeated 4K paints";
    enum { VIEWPORT_TILES = 26 * 15 };
    uint64_t used[ICON_MAX_SLOTS] = {0}, clock = 0;
    int keys[ICON_MAX_SLOTS] = {0}, count = ICON_DEFAULT_SLOTS;
    for (int i = 0; i < count; ++i) {
        keys[i] = i + 1;
        used[i] = ++clock;
    }

    for (int paint = 0; paint < 3; ++paint) {
        int loads = 0;
        for (int i = 0; i < VIEWPORT_TILES; ++i) {
            int key = ICON_DEFAULT_SLOTS + 1 + i;
            int slot = 0;
            while (slot < count && abs(keys[slot]) != key) ++slot;
            if (slot == count) {
                slot = icon_next_slot(count, limit, used);
                if (slot == count) ++count;
                keys[slot] = available ? key : -key;
                ++loads;
            }
            REQUIRE(keys[slot] == (available ? key : -key));
            used[slot] = ++clock;
        }
        REQUIRE(loads == (paint == 0 ? VIEWPORT_TILES : 0));
        if (paint == 0) {
            for (int i = 0; i < ICON_TYPE_MARGIN; ++i) {
                int slot = icon_next_slot(count, limit, used);
                if (slot == count) ++count;
                keys[slot] = -1 - i;
                used[slot] = ++clock;
            }
        }
    }
}

static void test_grid_cache(void) {
    stage = "checking grid cache sizing";
    int limit = icon_grid_slot_limit(3840, 2160, 148, 148);
    REQUIRE(limit == 27 * 16 + ICON_TYPE_MARGIN);
    REQUIRE(icon_grid_slot_limit(7680, 4320, 148, 148) == 53 * 31 + ICON_TYPE_MARGIN);
    REQUIRE(icon_grid_slot_limit(3840, 2160, 296, 296) == ICON_DEFAULT_SLOTS);
    REQUIRE(icon_grid_slot_limit(3840, 2160, 0, 0) == ICON_DEFAULT_SLOTS);
    REQUIRE(icon_grid_slot_limit(INT32_MAX, INT32_MAX, 1, 1) == ICON_MAX_SLOTS);
    check_grid_repaints(limit, true);
    check_grid_repaints(limit, false);
}

static void test_thumbnails(void) {
    // Solid-color 96×48 and 48×96 PNGs. The landscape's bottom quarter has half alpha.
    static const char landscape[] =
        "\x89\x50\x4e\x47\x0d\x0a\x1a\x0a\x00\x00\x00\x0d"
        "\x49\x48\x44\x52\x00\x00\x00\x60\x00\x00\x00\x30"
        "\x08\x06\x00\x00\x00\xee\x16\x7f\xcf\x00\x00\x00"
        "\x69\x49\x44\x41\x54\x78\xda\xed\xd3\x41\x11\x00"
        "\x20\x0c\x03\x41\x8a\x8b\xba\xc5\x5c\x45\x54\x0d"
        "\x78\xe0\xc3\x83\x3d\x09\xd9\x49\x74\xd6\x1e\x7a"
        "\xd6\x34\x01\x00\x00\x02\x00\x40\x00\x00\x08\x00"
        "\x00\x01\x00\x20\x00\x00\x04\x00\x80\x00\x00\x10"
        "\x00\x00\x02\x00\x40\x00\x00\x08\x00\x00\x01\x00"
        "\x20\x00\x00\x04\x00\x80\x00\x00\x10\x00\x00\xba"
        "\x2f\x3a\x6b\x99\xc1\x03\x00\x08\x00\x00\x01\x00"
        "\x20\x00\x00\x04\x00\x80\x00\x7c\xd1\x01\x6b\xbf"
        "\x05\x4c\x36\x45\x13\xe4\x00\x00\x00\x00\x49\x45"
        "\x4e\x44\xae\x42\x60\x82";
    static const char portrait[] =
        "\x89\x50\x4e\x47\x0d\x0a\x1a\x0a\x00\x00\x00\x0d"
        "\x49\x48\x44\x52\x00\x00\x00\x30\x00\x00\x00\x60"
        "\x08\x02\x00\x00\x00\xd4\xee\x66\x27\x00\x00\x00"
        "\x58\x49\x44\x41\x54\x78\xda\xed\xce\x01\x0d\x00"
        "\x30\x08\x00\x20\x7d\x11\xfb\x87\x31\x87\x35\x5e"
        "\xc3\x39\x48\x40\x56\x4f\x6c\xf2\x62\x19\x21\x21"
        "\x21\x21\x21\x21\x21\x21\x21\x21\x21\x21\x21\x21"
        "\x21\x21\x21\x21\x21\x21\x21\x21\x21\x21\x21\x21"
        "\x21\x21\x21\x21\x21\x21\x21\x21\x21\x21\x21\x21"
        "\x21\x21\x21\x21\x21\x21\x21\x21\x21\x21\x21\x21"
        "\x21\xa1\x9b\xa1\x0f\xce\x0b\x02\x93\xcf\x51\x0c"
        "\x77\x00\x00\x00\x00\x49\x45\x4e\x44\xae\x42\x60"
        "\x82";
    enum { LANDSCAPE, PORTRAIT, CORRUPT, JPEG };
    static const WCHAR *const names[] = {
        L"thumbnail landscape.png", L"thumbnail portrait.png", L"thumbnail corrupt.png", L"thumbnail progressive.JPEG"
    };
    static const char *const bytes[] = {landscape, portrait, landscape};
    static const DWORD lengths[] = {sizeof(landscape) - 1, sizeof(portrait) - 1, 12};
    stage = "creating image thumbnail fixtures";
    for (unsigned i = 0; i < ARRAYSIZE(names); ++i) {
        int n = swprintf(thumbnail_paths[i], MAX_PATH, L"%ls\\%ls", root, names[i]);
        REQUIRE(n > 0 && n < MAX_PATH);
        if (i == JPEG) {
            REQUIRE(CopyFileW(L"tools\\exe-icon-wasm\\tests\\fixtures\\thumbnail-progressive.jpg", thumbnail_paths[i], TRUE));
            continue;
        }
        HANDLE file = CreateFileW(thumbnail_paths[i], GENERIC_WRITE, 0, NULL, CREATE_NEW, FILE_ATTRIBUTE_NORMAL, NULL);
        REQUIRE(file != INVALID_HANDLE_VALUE);
        DWORD wrote = 0;
        REQUIRE(WriteFile(file, bytes[i], lengths[i], &wrote, NULL) && wrote == lengths[i]);
        REQUIRE(CloseHandle(file));
    }

    stage = "checking large grid spacing and landscape thumbnail pixels";
    select_view(1);
    search_fixture(names[LANDSCAPE], 1);
    LRESULT spacing = message(list, LVM_GETITEMSPACING, FALSE, 0);
    int stride = MulDiv(148, (int)GetDpiForWindow(list), 96);
    REQUIRE(LOWORD(spacing) == stride && HIWORD(spacing) == stride);
    COLORREF pink = RGB(217, 25, 197), cyan = RGB(31, 205, 231);
    // The pinned local-file reader requires native Windows volume information.
    if (use_msaa) expect_thumbnail_pixels(96, pink, pink, false, true, 0);

    stage = "checking progressive JPEG thumbnail after replacing the query";
    search_fixture(names[JPEG], 1);
    if (use_msaa) expect_thumbnail_pixels(96, RGB(255, 0, 0), RGB(0, 0, 255), false, false, 5);

    stage = "checking portrait thumbnail after replacing the query";
    search_fixture(names[PORTRAIT], 1);
    if (use_msaa) expect_thumbnail_pixels(96, cyan, cyan, true, false, 0);

    stage = "checking the compact table reuses the portrait thumbnail";
    select_view(0);
    if (use_msaa) expect_thumbnail_pixels(32, cyan, cyan, true, false, 0);

    stage = "checking corrupt image fallback in the compact table";
    search_fixture(names[CORRUPT], 1);
    expect_icon(cyan, false);
    for (unsigned i = 0; i < ARRAYSIZE(thumbnail_paths); ++i) {
        REQUIRE(DeleteFileW(thumbnail_paths[i]));
        thumbnail_paths[i][0] = 0;
    }
}

static void activate_panel_button(HWND button) {
    if (use_msaa) click(button);
    else message(button, BM_CLICK, 0, 0);
}

static void uncheck_display_preference(HWND checkbox) {
    REQUIRE(message(checkbox, BM_GETCHECK, 0, 0) == BST_CHECKED);
    activate_panel_button(checkbox);
    ULONGLONG deadline = GetTickCount64() + 5000;
    while (message(checkbox, BM_GETCHECK, 0, 0) != BST_UNCHECKED) REQUIRE(retry(deadline));
}

static void panels(void) {
    search_fixture(L"green test icon.exe", 1);
    stage = "opening Interface and checking preference controls";
    HWND settings = open_settings();
    HWND check = control(settings, 6104, L"Button");
    expect_text(check, L"Show EXE icons");
    expect_text(control(settings, 6105, L"Button"), L"Show AppImage icons");
    HWND highlight = control(settings, 6112, L"Button");
    HWND monospace = control(settings, 6113, L"Button");
    expect_text(highlight, L"Highlight matching text");
    expect_text(monospace, L"Right-align Size and Date in a monospaced font");
    stage = "unchecking Highlight matching text";
    uncheck_display_preference(highlight);
    stage = "unchecking Right-align Size and Date in a monospaced font";
    uncheck_display_preference(monospace);
    stage = "closing Interface after changing display preferences";
    bool checked = message(check, BM_GETCHECK, 0, 0) == BST_CHECKED;
    close_panel(settings);
    stage = "checking the icon rendered with the initial Show EXE icons preference";
    expect_icon(RGB(0, 255, 0), checked);
    // Exercise both directions without starting a new query or replacing its row.
    for (int i = 0; i < 2; ++i) {
        stage = "reopening Interface for Show EXE icons";
        settings = open_settings();
        check = control(settings, 6104, L"Button");
        stage = checked ? "unchecking Show EXE icons" : "checking Show EXE icons";
        activate_panel_button(check);
        checked = !checked;
        ULONGLONG deadline = GetTickCount64() + 5000;
        while ((message(check, BM_GETCHECK, 0, 0) == BST_CHECKED) != checked) REQUIRE(retry(deadline));
        stage = "closing Interface after changing Show EXE icons";
        close_panel(settings);
        stage = checked ? "checking the rendered embedded icon" : "checking the rendered fallback icon";
        expect_icon(RGB(0, 255, 0), checked);
    }
    stage = "opening Search syntax and checking its controls";
    if (use_msaa) {
        activate_main();
        key(VK_F1, false);
    } else {
        message(window, WM_COMMAND, FIRST_DRILL_COMMAND + MENU_SYNTAX, 0);
    }
    HWND help = find_window(L"#32770", L"Search syntax");
    REQUIRE(GetWindow(help, GW_OWNER) == window);
    REQUIRE(message(control(help, 6106, L"Edit"), WM_GETTEXTLENGTH, 0, 0) > 0);
    HWND reference = control(help, 6109, L"Button");
    REQUIRE(!IsWindowVisible(reference));
    stage = "expanding More pattern syntax";
    activate_panel_button(control(help, 6107, L"Button"));
    ULONGLONG deadline = GetTickCount64() + 5000;
    while (!IsWindowVisible(reference)) REQUIRE(retry(deadline));
    stage = "closing Search syntax";
    close_panel(help);
}

static void wait_for_exit(void) {
    REQUIRE(WaitForSingleObject(app.hProcess, 10000) == WAIT_OBJECT_0);
    DWORD code;
    REQUIRE(GetExitCodeProcess(app.hProcess, &code) && code == 0);
    CloseHandle(app.hProcess);
    app.hProcess = NULL;
}

static void bind_window(void) {
    window = find_window(L"DrillSearchWindow", L"Drill");
    edit = control(window, 101, L"Edit");
    combo = control(window, 102, L"ComboBox");
    list = control(window, 103, WC_LISTVIEWW);
    status = control(window, 104, L"Static");
    header = (HWND)message(list, LVM_GETHEADER, 0, 0);
    REQUIRE(header && message(header, HDM_GETITEMCOUNT, 0, 0) == 4);
    activate_main();
}

static const WCHAR search_pref_key[] = L"Software\\Drill\\Search";
static const WCHAR page_enabled_name[] = L"LimitResultsPerPage";
static const WCHAR page_size_name[] = L"ResultsPerPage";

static void clear_paging_preferences(void) {
    const WCHAR *const names[] = {page_enabled_name, page_size_name};
    for (size_t i = 0; i < ARRAYSIZE(names); ++i) {
        preserve_value(search_pref_key, names[i]);
        LSTATUS result = RegDeleteKeyValueW(HKEY_CURRENT_USER, search_pref_key, names[i]);
        REQUIRE(result == ERROR_SUCCESS || result == ERROR_FILE_NOT_FOUND || result == ERROR_PATH_NOT_FOUND);
    }
}

static const WCHAR ai_pref_key[] = L"Software\\Drill\\AI";
static const WCHAR mcp_enabled_name[] = L"McpEnabled";

static HWND open_ai_settings(void) {
    activate_main();
    message(window, WM_COMMAND, FIRST_DRILL_COMMAND + MENU_AI_SETTINGS, 0);
    HWND panel = find_window(L"#32770", L"AI");
    REQUIRE(GetWindow(panel, GW_OWNER) == window);
    return panel;
}

static void wait_for_mcp_preference(DWORD expected) {
    ULONGLONG deadline = GetTickCount64() + 5000;
    for (;;) {
        DWORD value, bytes = sizeof(value);
        if (RegGetValueW(HKEY_CURRENT_USER, ai_pref_key, mcp_enabled_name, RRF_RT_REG_DWORD,
                         NULL, &value, &bytes) == ERROR_SUCCESS && bytes == sizeof(value) && value == expected) return;
        REQUIRE(retry(deadline));
    }
}

static void ai_settings(const WCHAR *executable) {
    preserve_value(ai_pref_key, mcp_enabled_name);
    LSTATUS result = RegDeleteKeyValueW(HKEY_CURRENT_USER, ai_pref_key, mcp_enabled_name);
    REQUIRE(result == ERROR_SUCCESS || result == ERROR_FILE_NOT_FOUND || result == ERROR_PATH_NOT_FOUND);

    HWND panel = open_ai_settings();
    HWND checkbox = control(panel, 6130, L"Button");
    expect_text(checkbox, L"Enable MCP server");
    REQUIRE(message(checkbox, BM_GETCHECK, 0, 0) == BST_UNCHECKED);
    close_panel(panel);

    const DWORD wrong = 1;
    REQUIRE(RegSetKeyValueW(HKEY_CURRENT_USER, ai_pref_key, mcp_enabled_name,
                            REG_BINARY, &wrong, sizeof(wrong)) == ERROR_SUCCESS);
    panel = open_ai_settings();
    REQUIRE(message(control(panel, 6130, L"Button"), BM_GETCHECK, 0, 0) == BST_UNCHECKED);
    close_panel(panel);

    const DWORD unsupported = 2;
    REQUIRE(RegSetKeyValueW(HKEY_CURRENT_USER, ai_pref_key, mcp_enabled_name,
                            REG_DWORD, &unsupported, sizeof(unsupported)) == ERROR_SUCCESS);
    panel = open_ai_settings();
    checkbox = control(panel, 6130, L"Button");
    REQUIRE(message(checkbox, BM_GETCHECK, 0, 0) == BST_UNCHECKED);
    activate_panel_button(checkbox);
    wait_for_mcp_preference(1);
    close_panel(panel);
    message(window, WM_CLOSE, 0, 0);
    wait_for_exit();

    launch(executable, root, false);
    bind_window();
    panel = open_ai_settings();
    checkbox = control(panel, 6130, L"Button");
    REQUIRE(message(checkbox, BM_GETCHECK, 0, 0) == BST_CHECKED);
    activate_panel_button(checkbox);
    wait_for_mcp_preference(0);
    close_panel(panel);
    panel = open_ai_settings();
    REQUIRE(message(control(panel, 6130, L"Button"), BM_GETCHECK, 0, 0) == BST_UNCHECKED);
    close_panel(panel);
}

static HWND open_search_settings(void) {
    activate_main();
    // Accessibility clients invoke this same native menu command by ID.
    message(window, WM_COMMAND, FIRST_DRILL_COMMAND + MENU_SEARCH_SETTINGS, 0);
    HWND panel = find_window(L"#32770", L"Search");
    REQUIRE(GetWindow(panel, GW_OWNER) == window);
    return panel;
}

static void focus_paging_control(HWND panel, HWND target) {
    // Let the dialog manager select the control, as it does during Tab
    // navigation, before testing actual keyboard input.
    message(panel, WM_NEXTDLGCTL, (WPARAM)target, TRUE);
    wait_for_focus(target);
}

static void enter_page_size(HWND panel, const WCHAR *input, const WCHAR *displayed) {
    HWND field = control(panel, 6122, L"Edit");
    if (use_msaa) {
        focus_paging_control(panel, field);
        message(field, EM_SETSEL, 0, (LPARAM)-1);
        type_text(input);
        expect_text(field, input);
        key(VK_TAB, false);
        wait_for_focus(control(panel, IDCANCEL, L"Button"));
    } else {
        // Drive the edit and the same dialog command dispatched by Return.
        REQUIRE(message(field, WM_SETTEXT, 0, (LPARAM)input));
        expect_text(field, input);
        message(panel, WM_COMMAND, IDOK, 0);
    }
    expect_text(field, displayed);
}

static void close_paging_panel(HWND panel) {
    if (use_msaa) {
        focus_paging_control(panel, control(panel, IDCANCEL, L"Button"));
        key(VK_SPACE, false);
    } else {
        message(panel, WM_COMMAND, IDCANCEL, 0);
    }
    ULONGLONG deadline = GetTickCount64() + 5000;
    while (IsWindow(panel)) REQUIRE(retry(deadline));
    REQUIRE(IsWindowVisible(window));
}

static HWND paused_at(int count) {
    HWND resume = control(window, 106, L"Button");
    ULONGLONG deadline = GetTickCount64() + 5000;
    do {
        if (IsWindowVisible(resume) && message(list, LVM_GETITEMCOUNT, 0, 0) == count) return resume;
    } while (retry(deadline));
    fail("search did not pause at the configured page size");
    return NULL;
}

static void paging_settings(const WCHAR *executable) {
    HWND panel = open_search_settings();
    HWND enabled = control(panel, 6120, L"Button");
    REQUIRE(message(enabled, BM_GETCHECK, 0, 0) == BST_CHECKED);
    expect_text(control(panel, 6122, L"Edit"), L"10000");
    enter_page_size(panel, L"4294967295", L"4294967295");
    enter_page_size(panel, L"4294967296", L"4294967295");
    enter_page_size(panel, L"0", L"4294967295");
    enter_page_size(panel, L"1.5", L"4294967295");
    close_paging_panel(panel);
    DWORD size, bytes = sizeof(size);
    REQUIRE(RegGetValueW(HKEY_CURRENT_USER, search_pref_key, page_size_name, RRF_RT_REG_DWORD,
                         NULL, &size, &bytes) == ERROR_SUCCESS && size == MAXDWORD);

    panel = open_search_settings();
    expect_text(control(panel, 6122, L"Edit"), L"4294967295");
    enter_page_size(panel, L"2", L"2");
    close_paging_panel(panel);
    message(window, WM_CLOSE, 0, 0);
    wait_for_exit();

    launch(executable, root, false);
    bind_window();
    HWND resume = paused_at(2);
    if (use_msaa) click(resume);
    else message(resume, BM_CLICK, 0, 0);
    paused_at(4);
    panel = open_search_settings();
    enabled = control(panel, 6120, L"Button");
    REQUIRE(message(enabled, BM_GETCHECK, 0, 0) == BST_CHECKED);
    if (use_msaa) {
        focus_paging_control(panel, enabled);
        key(VK_SPACE, false);
    } else {
        message(enabled, BM_CLICK, 0, 0);
    }
    results(5);
    REQUIRE(!IsWindowVisible(resume) && !IsWindowEnabled(control(panel, 6122, L"Edit")));
    close_paging_panel(panel);
    message(window, WM_CLOSE, 0, 0);
    wait_for_exit();

    launch(executable, root, false);
    bind_window();
    results(5);
    panel = open_search_settings();
    enabled = control(panel, 6120, L"Button");
    REQUIRE(message(enabled, BM_GETCHECK, 0, 0) == BST_UNCHECKED);
    HWND field = control(panel, 6122, L"Edit");
    REQUIRE(!IsWindowEnabled(field));
    expect_text(field, L"2");
    close_paging_panel(panel);
}

static void check_first_bundle(const WCHAR *directory, const WCHAR *name, COLORREF color) {
    WCHAR expected[MAX_PATH];
    int n = swprintf(expected, ARRAYSIZE(expected), L"%ls\\%ls", directory, name);
    REQUIRE(n > 0 && (size_t)n < ARRAYSIZE(expected));
    // Also put a real row click between header clicks. Without this, the OS
    // can turn two quick sorts into one header click and one double-click.
    click_point(list, first_row());
    selected(0);
    copy_and_expect(expected);
    key(VK_UP, false);
    selected(-1);
    expect_icon(color, true);
}

static void bundle_icons(const WCHAR *executable) {
    WCHAR directory[MAX_PATH];
    DWORD length = GetFullPathNameW(L"tests\\native_ui\\fixtures\\mac-bundles", ARRAYSIZE(directory), directory, NULL);
    REQUIRE(length && length < ARRAYSIZE(directory));
    launch(executable, directory, !use_msaa);
    bind_window();
    // Both bundles coexist in one result set. Sorting reverses which bundle
    // occupies the first row, including when the image list already has icons.
    search_fixture(L"regex:^(Carmine|Jade)\\.app$", 2);
    click(header);
    check_first_bundle(directory, L"Carmine.app", RGB(255, 0, 0));
    click(header);
    check_first_bundle(directory, L"Jade.app", RGB(0, 255, 0));
    search_fixture(L"Missing.app", 1);
    IconSample application = expect_icon(CLR_INVALID, false);
    search_fixture(L"Contents", 3);
    IconSample folder = expect_icon(CLR_INVALID, false);
    REQUIRE(memcmp(&application, &folder, sizeof(folder)) != 0);
    message(window, WM_CLOSE, 0, 0);
    wait_for_exit();
}

static void wait_for_bounds(const RECT *bounds) {
    RECT actual = {0};
    ULONGLONG deadline = GetTickCount64() + 5000;
    do {
        REQUIRE(GetWindowRect(window, &actual));
        if (!IsZoomed(window) && labs(actual.left - bounds->left) <= 1 &&
            labs(actual.top - bounds->top) <= 1 && labs(actual.right - bounds->right) <= 1 &&
            labs(actual.bottom - bounds->bottom) <= 1) return;
    } while (retry(deadline));
    fprintf(stderr, "Expected normal bounds (%ld,%ld,%ld,%ld), got (%ld,%ld,%ld,%ld), zoomed=%d\n",
            bounds->left, bounds->top, bounds->right, bounds->bottom,
            actual.left, actual.top, actual.right, actual.bottom, IsZoomed(window));
    fail("restoring window placement");
}

static void wait_for_maximized(void) {
    ULONGLONG deadline = GetTickCount64() + 5000;
    while (!IsZoomed(window)) REQUIRE(retry(deadline));
}

static void check_geometry(const WCHAR *executable) {
    message(window, WM_SYSCOMMAND, SC_RESTORE, 0);
    MONITORINFO monitor = {0};
    monitor.cbSize = sizeof(monitor);
    REQUIRE(GetMonitorInfoW(MonitorFromWindow(window, MONITOR_DEFAULTTONEAREST), &monitor));
    RECT work = monitor.rcWork;
    LONG width = (work.right - work.left) * 3 / 4, height = (work.bottom - work.top) * 3 / 4;
    RECT normal = {work.left + 29, work.top + 21, work.left + 29 + width, work.top + 21 + height};
    REQUIRE(SetWindowPos(window, NULL, normal.left, normal.top, width, height,
                         SWP_NOACTIVATE | SWP_NOZORDER));
    wait_for_bounds(&normal);
    activate_main();
    click(edit);
    wait_for_focus(edit);
    key(VK_ESCAPE, false);
    wait_for_exit();

    launch(executable, root, false);
    window = find_window(L"DrillSearchWindow", L"Drill");
    HWND settings = open_settings();
    REQUIRE(message(control(settings, 6112, L"Button"), BM_GETCHECK, 0, 0) == BST_UNCHECKED);
    REQUIRE(message(control(settings, 6113, L"Button"), BM_GETCHECK, 0, 0) == BST_UNCHECKED);
    close_panel(settings);
    wait_for_bounds(&normal);
    message(window, WM_SYSCOMMAND, SC_MAXIMIZE, 0);
    wait_for_maximized();
    message(window, WM_CLOSE, 0, 0);
    wait_for_exit();

    launch(executable, root, false);
    window = find_window(L"DrillSearchWindow", L"Drill");
    wait_for_maximized();
    message(window, WM_SYSCOMMAND, SC_RESTORE, 0);
    wait_for_bounds(&normal);
    message(window, WM_CLOSE, 0, 0);
    wait_for_exit();
}

int wmain(int argc, WCHAR **argv) {
    use_msaa = !(argc == 3 && wcscmp(argv[2], L"--wine") == 0);
    if (argc != 2 && use_msaa) {
        fputs("Usage on a controlled desktop: drill-native-window.exe <path-to-Drill.exe>\n", stderr);
        return 2;
    }
    test_grid_cache();
    stage = "startup";
    if (use_msaa) {
        REQUIRE(SUCCEEDED(CoInitializeEx(NULL, COINIT_APARTMENTTHREADED)));
    } else {
        reserve_bridge();
    }
    // Keep hit-test coordinates in physical pixels on scaled displays.
    SetProcessDPIAware();
    atexit(clean_up);
    preserve_value(L"Software\\Drill\\Interface", L"WindowPlacement");
    preserve_value(L"Software\\Drill\\Interface", L"ShowExeIcons");
    preserve_value(L"Software\\Drill\\Interface", L"HighlightMatchingText");
    preserve_value(L"Software\\Drill\\Interface", L"MonospacedMetadataColumns");
    RegDeleteKeyValueW(HKEY_CURRENT_USER, L"Software\\Drill\\Interface", L"HighlightMatchingText");
    RegDeleteKeyValueW(HKEY_CURRENT_USER, L"Software\\Drill\\Interface", L"MonospacedMetadataColumns");
    clear_paging_preferences();
    fixture();
    launch(argv[1], root, false);
    bind_window();
    REQUIRE(message(combo, CB_GETCOUNT, 0, 0) == 2 && message(combo, CB_GETCURSEL, 0, 0) == 0);
    expect_text(edit, L"");
    results(4);
    REQUIRE(!IsWindowVisible(control(window, 106, L"Button")));
    stage = "typing and sorting";
    search_and_sort();
    test_result_views();
    test_tree_disclosure();
    filter_and_launch();
    if (use_msaa) {
        stage = "keeping installed Notepad outside explicit-root Files search";
        search_fixture(L"notepad.exe", 0);
        stage = "keeping installed Notepad outside explicit-root Apps search";
        choose_mode(1);
        search_fixture(L"NOTEPAD.EXE", 0);
        choose_mode(0);
        results(0);
    }
    stage = "settings and icon rendering";
    panels();
    test_thumbnails();
    stage = "paging settings and Continue";
    paging_settings(argv[1]);
    stage = "persisting the MCP opt-in";
    ai_settings(argv[1]);
    stage = "restoring window geometry";
    check_geometry(argv[1]);
    REQUIRE(launches() == 2);
    stage = "displaying macOS bundle icons";
    bundle_icons(argv[1]);
    if (use_msaa) CoUninitialize();
    fputs("Native Windows search, selection, clipboard, sorting, result views, launch shortcuts, panels, paging, AI settings, geometry, thumbnails and bundle icons passed.\n",
          use_msaa ? stdout : stderr);
    return 0;
}
