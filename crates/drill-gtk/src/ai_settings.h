#ifndef DRILL_GTK_AI_SETTINGS_H
#define DRILL_GTK_AI_SETTINGS_H

#include <glib.h>

gboolean drill_gtk_mcp_enabled(void);
gboolean drill_gtk_set_mcp_enabled(gboolean enabled, GError **error);

#endif
