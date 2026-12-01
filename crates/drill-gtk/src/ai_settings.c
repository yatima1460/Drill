#include "ai_settings.h"
#include <errno.h>

static char *config_path(void) {
    return g_build_filename(g_get_user_config_dir(), "drill", "ai.ini", NULL);
}

gboolean drill_gtk_mcp_enabled(void) {
    g_autofree char *path = config_path();
    g_autoptr(GKeyFile) file = g_key_file_new();
    if (!g_key_file_load_from_file(file, path, G_KEY_FILE_NONE, NULL))
        return FALSE;
    return g_key_file_get_boolean(file, "AI", "mcp_enabled", NULL);
}

gboolean drill_gtk_set_mcp_enabled(gboolean enabled, GError **error) {
    g_autofree char *path = config_path();
    g_autofree char *dir = g_path_get_dirname(path);
    if (g_mkdir_with_parents(dir, 0700) != 0) {
        int code = errno;
        g_set_error_literal(error, G_FILE_ERROR, g_file_error_from_errno(code), g_strerror(code));
        return FALSE;
    }

    g_autoptr(GKeyFile) file = g_key_file_new();
    g_key_file_set_boolean(file, "AI", "mcp_enabled", enabled);
    return g_key_file_save_to_file(file, path, error);
}
