#include "mcp_preference.h"

static const WCHAR key[] = L"Software\\Drill\\AI";
static const WCHAR name[] = L"McpEnabled";

bool drill_windows_mcp_enabled(void) {
    DWORD value = 0, bytes = sizeof(value);
    return RegGetValueW(HKEY_CURRENT_USER, key, name, RRF_RT_REG_DWORD,
                        NULL, &value, &bytes) == ERROR_SUCCESS &&
           bytes == sizeof(value) && value == 1;
}

LSTATUS drill_windows_set_mcp_enabled(bool enabled) {
    DWORD value = enabled ? 1 : 0;
    return RegSetKeyValueW(HKEY_CURRENT_USER, key, name, REG_DWORD, &value, sizeof(value));
}
