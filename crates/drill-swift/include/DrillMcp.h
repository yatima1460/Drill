#ifndef DRILL_MCP_H
#define DRILL_MCP_H

#include <stdbool.h>
#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

/* Runs the stdio server synchronously and returns a process exit status.
 * is_enabled reads the user's current opt-in and is called during this run. */
int32_t drill_mcp_run(bool (*is_enabled)(void));

#ifdef __cplusplus
}
#endif

#endif
