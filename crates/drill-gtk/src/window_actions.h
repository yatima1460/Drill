#ifndef DRILL_WINDOW_ACTIONS_H
#define DRILL_WINDOW_ACTIONS_H

#include <gtk/gtk.h>
#include "DrillDesktop.h"

typedef struct DrillGtkActions DrillGtkActions;
typedef enum { DRILL_GTK_TABLE, DRILL_GTK_GRID, DRILL_GTK_LIST, DRILL_GTK_TREE } DrillGtkViewMode;

DrillGtkActions *drill_gtk_actions_new(GtkWindow *window, GtkWidget *search_entry,
                                      GtkWidget *results, DrillModel *model,
                                      void (*view_changed)(void *, DrillGtkViewMode),
                                      void (*display_changed)(void *), void *context);
void drill_gtk_actions_set_view(DrillGtkActions *actions, GtkWidget *view);
void drill_gtk_actions_grid_visible(DrillGtkActions *actions, guint visible);
gboolean drill_gtk_actions_highlight_matches(const DrillGtkActions *actions);
gboolean drill_gtk_actions_monospaced_metadata(const DrillGtkActions *actions);
void drill_gtk_actions_free(DrillGtkActions *actions);
GtkWidget *drill_gtk_actions_menubar(DrillGtkActions *actions);
void drill_gtk_actions_update(DrillGtkActions *actions, const DrillState *state, bool selection_hidden);
void drill_gtk_actions_select(DrillGtkActions *actions, uint64_t id);
void drill_gtk_actions_open(DrillGtkActions *actions, const DrillRow *row);
void drill_gtk_actions_popup(DrillGtkActions *actions, const DrillRow *row, GdkEvent *event);
/* Caller owns the returned reference, if any. */
GdkPixbuf *drill_gtk_row_icon(DrillGtkActions *actions, DrillModel *model,
                             uint64_t id, const DrillRow *row, gboolean large);

#endif
