#ifndef DRILL_GTK_WINDOW_TABLE_H
#define DRILL_GTK_WINDOW_TABLE_H
#include "window_actions.h"

typedef struct DrillGtkTable DrillGtkTable;
DrillGtkTable *drill_gtk_table_new(GtkTreeView *view, GtkWidget *entry,
                                  DrillModel *model, DrillGtkActions *actions);
GtkWidget *drill_gtk_table_widget(DrillGtkTable *table);
GtkWidget *drill_gtk_table_view(DrillGtkTable *table);
bool drill_gtk_table_hides_selection(const DrillGtkTable *table);
void drill_gtk_table_free(DrillGtkTable *table);
void drill_gtk_table_query(DrillGtkTable *table, const char *query, bool apps);
void drill_gtk_table_set_mode(DrillGtkTable *table, DrillGtkViewMode mode);
void drill_gtk_table_display_changed(DrillGtkTable *table);
void drill_gtk_table_update(DrillGtkTable *table, const DrillState *state);
void drill_gtk_table_move(DrillGtkTable *table, int offset);
void drill_gtk_table_open_selected(DrillGtkTable *table);
#endif
