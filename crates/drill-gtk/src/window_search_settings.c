#include "window_search_settings.h"
#include <errno.h>

struct DrillGtkSearchSettings {
    GtkWindow *parent;
    DrillModel *model;
    GtkWidget *dialog;
    char *config;
    gboolean enabled;
    uint32_t page_size;
};

static void read_preferences(DrillGtkSearchSettings *settings) {
    settings->enabled = TRUE;
    settings->page_size = DRILL_DEFAULT_PAGE_SIZE;
    g_autoptr(GKeyFile) file = g_key_file_new();
    if (!g_key_file_load_from_file(file, settings->config, G_KEY_FILE_NONE, NULL))
        return;

    g_autoptr(GError) error = NULL;
    gboolean enabled = g_key_file_get_boolean(file, "Search", "limit_results", &error);
    if (!error)
        settings->enabled = enabled;
    g_autofree char *value = g_key_file_get_string(file, "Search", "results_per_page", NULL);
    guint64 page_size;
    if (value && g_ascii_string_to_unsigned(value, 10, 1, UINT32_MAX, &page_size, NULL))
        settings->page_size = (uint32_t)page_size;
}

static void save_preferences(DrillGtkSearchSettings *settings) {
    g_autofree char *dir = g_path_get_dirname(settings->config);
    if (g_mkdir_with_parents(dir, 0700) != 0) {
        g_warning("Could not create the Drill settings directory: %s", g_strerror(errno));
        return;
    }
    g_autoptr(GKeyFile) file = g_key_file_new();
    g_key_file_set_boolean(file, "Search", "limit_results", settings->enabled);
    g_key_file_set_uint64(file, "Search", "results_per_page", settings->page_size);
    g_autoptr(GError) error = NULL;
    if (!g_key_file_save_to_file(file, settings->config, &error))
        g_warning("Could not save Drill search preferences: %s", error->message);
}

static void apply_preferences(const DrillGtkSearchSettings *settings) {
    drill_model_set_page_size(settings->model, settings->enabled ? settings->page_size : 0);
}

DrillGtkSearchSettings *drill_gtk_search_settings_new(GtkWindow *parent, DrillModel *model) {
    DrillGtkSearchSettings *settings = g_new0(DrillGtkSearchSettings, 1);
    settings->parent = parent;
    settings->model = model;
    settings->config = g_build_filename(g_get_user_config_dir(), "drill", "search.ini", NULL);
    read_preferences(settings);
    apply_preferences(settings);
    return settings;
}

void drill_gtk_search_settings_free(DrillGtkSearchSettings *settings) {
    if (!settings)
        return;
    if (settings->dialog)
        gtk_widget_destroy(settings->dialog);
    g_free(settings->config);
    g_free(settings);
}

static void changed_enabled(GtkToggleButton *toggle, DrillGtkSearchSettings *settings) {
    settings->enabled = gtk_toggle_button_get_active(toggle);
    apply_preferences(settings);
    save_preferences(settings);
}

static gint parse_page_size(GtkSpinButton *spin, gdouble *result, gpointer unused) {
    (void)unused;
    const char *text = gtk_entry_get_text(GTK_ENTRY(spin));
    guint64 value;
    if (!g_ascii_string_to_unsigned(text, 10, 1, UINT32_MAX, &value, NULL))
        return GTK_INPUT_ERROR;
    *result = (gdouble)value;
    return TRUE;
}

static void changed_page_size(GtkSpinButton *spin, DrillGtkSearchSettings *settings) {
    uint32_t value = (uint32_t)gtk_spin_button_get_value(spin);
    if (value == settings->page_size)
        return;
    settings->page_size = value;
    apply_preferences(settings);
    save_preferences(settings);
}

static void close_dialog(GtkDialog *dialog, gint response, GtkSpinButton *spin) {
    (void)response;
    if (gtk_widget_is_sensitive(GTK_WIDGET(spin)))
        gtk_spin_button_update(spin);
    gtk_widget_destroy(GTK_WIDGET(dialog));
}

void drill_gtk_show_search_settings(DrillGtkSearchSettings *settings) {
    if (!settings)
        return;
    if (settings->dialog) {
        gtk_window_present(GTK_WINDOW(settings->dialog));
        return;
    }

    settings->dialog = gtk_dialog_new_with_buttons("Search", settings->parent,
                                                   GTK_DIALOG_DESTROY_WITH_PARENT,
                                                   "_Close", GTK_RESPONSE_CLOSE, NULL);
    g_signal_connect(settings->dialog, "destroy", G_CALLBACK(gtk_widget_destroyed), &settings->dialog);
    GtkWidget *content = gtk_dialog_get_content_area(GTK_DIALOG(settings->dialog));
    gtk_container_set_border_width(GTK_CONTAINER(content), 16);
    gtk_box_set_spacing(GTK_BOX(content), 8);

    GtkWidget *toggle = gtk_check_button_new_with_mnemonic("_Pause after a page of results");
    gtk_toggle_button_set_active(GTK_TOGGLE_BUTTON(toggle), settings->enabled);
    gtk_box_pack_start(GTK_BOX(content), toggle, FALSE, FALSE, 0);

    GtkWidget *row = gtk_box_new(GTK_ORIENTATION_HORIZONTAL, 12);
    GtkWidget *label = gtk_label_new_with_mnemonic("_Results per page");
    GtkWidget *spin = gtk_spin_button_new_with_range(1, UINT32_MAX, 1);
    gtk_spin_button_set_update_policy(GTK_SPIN_BUTTON(spin), GTK_UPDATE_IF_VALID);
    gtk_spin_button_set_value(GTK_SPIN_BUTTON(spin), settings->page_size);
    gtk_entry_set_width_chars(GTK_ENTRY(spin), 10);
    gtk_entry_set_max_width_chars(GTK_ENTRY(spin), 10);
    gtk_label_set_mnemonic_widget(GTK_LABEL(label), spin);
    atk_object_set_name(gtk_widget_get_accessible(spin), gtk_label_get_text(GTK_LABEL(label)));
    gtk_box_pack_start(GTK_BOX(row), label, FALSE, FALSE, 0);
    gtk_box_pack_start(GTK_BOX(row), spin, FALSE, FALSE, 0);
    gtk_box_pack_start(GTK_BOX(content), row, FALSE, FALSE, 0);

    g_object_bind_property(toggle, "active", row, "sensitive", G_BINDING_SYNC_CREATE);
    g_signal_connect(toggle, "toggled", G_CALLBACK(changed_enabled), settings);
    g_signal_connect(spin, "input", G_CALLBACK(parse_page_size), NULL);
    g_signal_connect(spin, "value-changed", G_CALLBACK(changed_page_size), settings);
    g_signal_connect(settings->dialog, "response", G_CALLBACK(close_dialog), spin);
    gtk_widget_show_all(settings->dialog);
}
