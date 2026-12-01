#ifndef DRILL_GTK_WINDOW_SEARCH_SETTINGS_H
#define DRILL_GTK_WINDOW_SEARCH_SETTINGS_H

#include "DrillDesktop.h"
#include <gtk/gtk.h>

typedef struct DrillGtkSearchSettings DrillGtkSearchSettings;

DrillGtkSearchSettings *drill_gtk_search_settings_new(GtkWindow *parent, DrillModel *model);
void drill_gtk_show_search_settings(DrillGtkSearchSettings *settings);
void drill_gtk_search_settings_free(DrillGtkSearchSettings *settings);

#endif
