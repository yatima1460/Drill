#ifndef DRILL_MCP_PREFERENCE_H
#define DRILL_MCP_PREFERENCE_H

#include <windows.h>
#include <stdbool.h>

bool drill_windows_mcp_enabled(void);
LSTATUS drill_windows_set_mcp_enabled(bool enabled);

#endif
