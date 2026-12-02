#include "window_table.h"
#include "../../drill-query/ffi/DrillHighlight.h"

enum { NODE_ID, NODE_ROW, NODE_NAME };
enum { GRID_WIDTH = 144, GRID_LABEL_LINES = 2, GRID_LABEL_PADDING = 2 };

typedef struct TreeEntry TreeEntry;

typedef struct {
    TreeEntry *last;
    gint count;
} TreeSiblings;

struct TreeEntry {
    uint64_t id, row_id;
    GtkTreeIter iter;
    TreeSiblings children;
    gint sibling_index;
    bool collapsed;
};

typedef struct {
    GArray *indices;
    TreeEntry *last;
    TreeSiblings *siblings;
    bool changed;
} SiblingOrder;

struct DrillGtkTable {
    GtkWidget *stack, *entry;
    GtkTreeView *flat, *tree;
    GtkIconView *grid;
    GtkListStore *positions;
    GtkTreeStore *hierarchy;
    GHashTable *nodes, *result_nodes;
    TreeSiblings roots;
    size_t tree_nodes, tree_rows;
    GtkCellRenderer *metadata[2];
    DrillModel *model;
    DrillGtkActions *actions;
    DrillHighlightQuery *query;
    DrillGtkViewMode mode;
    int count, sort_column, grid_first, grid_last;
    bool ascending, applying, apps, expanding_tree, collapsing_tree;
    uint64_t selection, hidden_tree_selection;
    uint64_t first_press, tree_revision, tree_order_revision, grid_revision;
    GdkRGBA alternate;
};

GtkWidget *drill_gtk_table_view(DrillGtkTable *table) {
    switch (table->mode) {
    case DRILL_GTK_GRID: return GTK_WIDGET(table->grid);
    case DRILL_GTK_TREE: return GTK_WIDGET(table->tree);
    default: return GTK_WIDGET(table->flat);
    }
}

bool drill_gtk_table_hides_selection(const DrillGtkTable *table) {
    return table->mode == DRILL_GTK_TREE && table->hidden_tree_selection != 0;
}

static uint64_t iter_id(DrillGtkTable *table, GtkTreeModel *model, GtkTreeIter *iter) {
    if (model == GTK_TREE_MODEL(table->hierarchy)) {
        uint64_t row;
        gtk_tree_model_get(model, iter, NODE_ROW, &row, -1);
        return row;
    }
    int index;
    gtk_tree_model_get(model, iter, 0, &index, -1);
    return drill_row_id(table->model, index);
}

static uint64_t path_id(DrillGtkTable *table, GtkTreePath *path, bool for_pointer) {
    if (!path)
        return 0;
    GtkTreeModel *model = table->mode == DRILL_GTK_TREE ? GTK_TREE_MODEL(table->hierarchy)
                                                       : GTK_TREE_MODEL(table->positions);
    GtkTreeIter iter;
    if (!gtk_tree_model_get_iter(model, &iter, path))
        return 0;
    if (table->mode == DRILL_GTK_TREE && for_pointer) {
        uint64_t node;
        gtk_tree_model_get(model, &iter, NODE_ID, &node, -1);
        return node;
    }
    return iter_id(table, model, &iter);
}

static GtkTreePath *selected_path(DrillGtkTable *table) {
    if (table->mode == DRILL_GTK_GRID) {
        GList *items = gtk_icon_view_get_selected_items(table->grid);
        GtkTreePath *path = items ? items->data : NULL;
        g_list_free(items); // The icon view uses GTK_SELECTION_SINGLE.
        return path;
    }
    GtkTreeView *view = table->mode == DRILL_GTK_TREE ? table->tree : table->flat;
    GtkTreeIter iter;
    GtkTreeModel *model;
    return gtk_tree_selection_get_selected(gtk_tree_view_get_selection(view), &model, &iter)
        ? gtk_tree_model_get_path(model, &iter) : NULL;
}

static void select_path(DrillGtkTable *table, GtkTreePath *path) {
    if (table->mode == DRILL_GTK_GRID) {
        if (path) {
            gtk_icon_view_set_cursor(table->grid, path, NULL, FALSE);
            gtk_icon_view_select_path(table->grid, path);
            gtk_icon_view_scroll_to_path(table->grid, path, FALSE, 0, 0);
        } else {
            gtk_icon_view_unselect_all(table->grid);
        }
        return;
    }
    GtkTreeView *view = table->mode == DRILL_GTK_TREE ? table->tree : table->flat;
    if (path) {
        gtk_tree_view_set_cursor(view, path, NULL, FALSE);
        gtk_tree_view_scroll_to_cell(view, path, NULL, FALSE, 0, 0);
    } else {
        gtk_tree_selection_unselect_all(gtk_tree_view_get_selection(view));
    }
}

static GtkTreePath *next_tree_path(DrillGtkTable *table, GtkTreePath *path, int offset) {
    GtkTreeModel *model = GTK_TREE_MODEL(table->hierarchy);
    GtkTreeIter iter;
    if (!path || !gtk_tree_model_get_iter(model, &iter, path)) {
        return offset > 0 && gtk_tree_model_iter_children(model, &iter, NULL)
            ? gtk_tree_model_get_path(model, &iter) : NULL;
    }
    if (offset > 0) {
        GtkTreeIter child;
        if (gtk_tree_view_row_expanded(table->tree, path) && gtk_tree_model_iter_children(model, &child, &iter))
            return gtk_tree_model_get_path(model, &child);
        GtkTreePath *next = gtk_tree_path_copy(path);
        do {
            gtk_tree_path_next(next);
            if (gtk_tree_model_get_iter(model, &iter, next))
                return next;
        } while (gtk_tree_path_up(next) && gtk_tree_path_get_depth(next) > 0);
        gtk_tree_path_free(next);
        return NULL;
    }
    GtkTreeIter previous = iter;
    if (!gtk_tree_model_iter_previous(model, &previous)) {
        GtkTreeIter parent;
        return gtk_tree_model_iter_parent(model, &parent, &iter) ? gtk_tree_model_get_path(model, &parent) : NULL;
    }
    GtkTreePath *prior = gtk_tree_model_get_path(model, &previous);
    int children;
    while (gtk_tree_view_row_expanded(table->tree, prior) &&
           (children = gtk_tree_model_iter_n_children(model, &previous)) > 0) {
        gtk_tree_path_append_index(prior, children - 1);
        gtk_tree_model_get_iter(model, &previous, prior);
    }
    return prior;
}

void drill_gtk_table_move(DrillGtkTable *table, int offset) {
    g_autoptr(GtkTreePath) current = selected_path(table);
    g_autoptr(GtkTreePath) next = NULL;
    if (table->mode == DRILL_GTK_TREE) {
        next = next_tree_path(table, current, offset);
        while (next && !path_id(table, next, false)) {
            GtkTreePath *candidate = next_tree_path(table, next, offset);
            gtk_tree_path_free(next);
            next = candidate;
        }
        if (!next && offset > 0)
            return;
    } else if (table->count) {
        int position = current ? gtk_tree_path_get_indices(current)[0] : -1;
        position = CLAMP(position + offset, -1, table->count - 1);
        if (position >= 0)
            next = gtk_tree_path_new_from_indices(position, -1);
    }
    select_path(table, next);
}

static void activate_path(DrillGtkTable *table, GtkTreePath *path, bool pointer) {
    if (pointer && path_id(table, path, true) != table->first_press)
        return;
    uint64_t id = path_id(table, path, false);
    DrillRow row;
    if (!drill_gtk_table_hides_selection(table) && id && drill_row(table->model, id, &row)) {
        drill_gtk_actions_open(table->actions, &row);
    } else if (table->mode == DRILL_GTK_TREE && path) {
        if (gtk_tree_view_row_expanded(table->tree, path))
            gtk_tree_view_collapse_row(table->tree, path);
        else
            gtk_tree_view_expand_row(table->tree, path, FALSE);
    }
}

void drill_gtk_table_open_selected(DrillGtkTable *table) {
    g_autoptr(GtkTreePath) path = selected_path(table);
    activate_path(table, path, false);
}

static void publish_selection(DrillGtkTable *table, uint64_t id) {
    table->selection = id;
    if (table->mode == DRILL_GTK_TREE)
        table->hidden_tree_selection = 0;
    drill_select(table->model, id);
    drill_gtk_actions_select(table->actions, id);
}

static void changed_selection(GtkWidget *view, DrillGtkTable *table) {
    if (table->applying || table->collapsing_tree || view != drill_gtk_table_view(table) ||
        gtk_widget_in_destruction(view))
        return;
    g_autoptr(GtkTreePath) path = selected_path(table);
    uint64_t id = path_id(table, path, false);
    if (table->mode == DRILL_GTK_TREE && path && !id) {
        // A grouping row can take the native caret before its label activates.
        table->hidden_tree_selection = table->selection;
        drill_gtk_actions_select(table->actions, 0);
        return;
    }
    publish_selection(table, id);
}

static void tree_selection_changed(GtkTreeSelection *selection, DrillGtkTable *table) {
    changed_selection(GTK_WIDGET(gtk_tree_selection_get_tree_view(selection)), table);
}

static GtkTreePath *hit_path(GtkWidget *view, int x, int y) {
    if (GTK_IS_ICON_VIEW(view))
        return gtk_icon_view_get_path_at_pos(GTK_ICON_VIEW(view), x, y);
    GtkTreePath *path = NULL;
    gtk_tree_view_get_path_at_pos(GTK_TREE_VIEW(view), x, y, &path, NULL, NULL, NULL);
    return path;
}

static void capture_press(GtkGestureMultiPress *gesture, int count,
                          double x, double y, DrillGtkTable *table) {
    if (count != 1)
        return;
    GtkWidget *view = gtk_event_controller_get_widget(GTK_EVENT_CONTROLLER(gesture));
    int bin_x, bin_y;
    if (GTK_IS_ICON_VIEW(view))
        gtk_icon_view_convert_widget_to_bin_window_coords(GTK_ICON_VIEW(view), (int)x, (int)y, &bin_x, &bin_y);
    else
        gtk_tree_view_convert_widget_to_bin_window_coords(GTK_TREE_VIEW(view), (int)x, (int)y, &bin_x, &bin_y);
    g_autoptr(GtkTreePath) path = hit_path(view, bin_x, bin_y);
    table->first_press = path_id(table, path, true);
    if (drill_gtk_table_hides_selection(table) && path) {
        uint64_t id = path_id(table, path, false);
        GdkRectangle area;
        gtk_tree_view_get_cell_area(table->tree, path, gtk_tree_view_get_column(table->tree, 0), &area);
        // The text and icon rectangle excludes the disclosure control.
        if (id && bin_x >= area.x && bin_x < area.x + area.width)
            publish_selection(table, id);
    }
}

static void item_activated(GtkWidget *view, GtkTreePath *path, DrillGtkTable *table) {
    if (view != drill_gtk_table_view(table))
        return;
    g_autoptr(GdkEvent) event = gtk_get_current_event();
    bool pointer = event && (event->type == GDK_BUTTON_PRESS || event->type == GDK_2BUTTON_PRESS ||
                             event->type == GDK_BUTTON_RELEASE || event->type == GDK_TOUCH_BEGIN ||
                             event->type == GDK_TOUCH_END);
    activate_path(table, path, pointer);
}

static void row_activated(GtkTreeView *view, GtkTreePath *path,
                          GtkTreeViewColumn *column G_GNUC_UNUSED, DrillGtkTable *table) {
    item_activated(GTK_WIDGET(view), path, table);
}

static gboolean button_press(GtkWidget *view, GdkEventButton *event, DrillGtkTable *table) {
    if (event->type != GDK_BUTTON_PRESS || !gdk_event_triggers_context_menu((GdkEvent *)event))
        return FALSE;
    if (GTK_IS_TREE_VIEW(view) && event->window != gtk_tree_view_get_bin_window(GTK_TREE_VIEW(view)))
        return FALSE;
    g_autoptr(GtkTreePath) path = hit_path(view, (int)event->x, (int)event->y);
    uint64_t id = path_id(table, path, false);
    if (!id)
        return FALSE;
    gtk_widget_grab_focus(view);
    select_path(table, path);
    if (drill_gtk_table_hides_selection(table))
        publish_selection(table, id);
    DrillRow row;
    if (drill_row(table->model, id, &row))
        drill_gtk_actions_popup(table->actions, &row, (GdkEvent *)event);
    return TRUE;
}

static gboolean keyboard_popup(GtkWidget *view G_GNUC_UNUSED, DrillGtkTable *table) {
    if (drill_gtk_table_hides_selection(table))
        return FALSE;
    g_autoptr(GtkTreePath) path = selected_path(table);
    DrillRow row;
    uint64_t id = path_id(table, path, false);
    if (!id || !drill_row(table->model, id, &row))
        return FALSE;
    drill_gtk_actions_popup(table->actions, &row, NULL);
    return TRUE;
}

static gboolean view_key(GtkWidget *view G_GNUC_UNUSED, GdkEventKey *event, DrillGtkTable *table) {
    if ((event->state & gtk_accelerator_get_default_mod_mask()) ||
        (event->keyval != GDK_KEY_Up && event->keyval != GDK_KEY_KP_Up))
        return FALSE;
    g_autoptr(GtkTreePath) path = selected_path(table);
    bool top = path && gtk_tree_path_get_depth(path) == 1 && gtk_tree_path_get_indices(path)[0] == 0;
    if (table->mode == DRILL_GTK_GRID && path)
        top = gtk_icon_view_get_item_row(table->grid, path) == 0;
    if (!top)
        return FALSE;
    select_path(table, NULL);
    gtk_widget_grab_focus(table->entry);
    return TRUE;
}

static gboolean tooltip(GtkWidget *view, gint x, gint y, gboolean keyboard,
                        GtkTooltip *tip, DrillGtkTable *table) {
    GtkTreeModel *model;
    GtkTreeIter iter;
    GtkTreePath *path;
    bool grid = GTK_IS_ICON_VIEW(view);
    gboolean context = grid
        ? gtk_icon_view_get_tooltip_context(GTK_ICON_VIEW(view), &x, &y, keyboard, &model, &path, &iter)
        : gtk_tree_view_get_tooltip_context(GTK_TREE_VIEW(view), &x, &y, keyboard, &model, &path, &iter);
    if (!context)
        return FALSE;
    DrillRow row;
    uint64_t id = iter_id(table, model, &iter);
    bool found = id && drill_row(table->model, id, &row);
    if (found) {
        g_autofree char *display = g_filename_display_name(row.path);
        gtk_tooltip_set_text(tip, display);
        if (grid)
            gtk_icon_view_set_tooltip_item(GTK_ICON_VIEW(view), tip, path);
        else
            gtk_tree_view_set_tooltip_row(GTK_TREE_VIEW(view), tip, path);
    }
    gtk_tree_path_free(path);
    return found;
}

static void style_updated(GtkWidget *widget, DrillGtkTable *table) {
    GtkStyleContext *style = gtk_widget_get_style_context(widget);
    // Blend the theme text over its actual base, including custom and dark themes.
    gtk_style_context_get_color(style, GTK_STATE_FLAG_NORMAL, &table->alternate);
    table->alternate.alpha = 0.055;
}

static void bold_span(void *data, size_t start, size_t length) {
    if (start > G_MAXUINT || length > G_MAXUINT - start)
        return;
    PangoAttribute *weight = pango_attr_weight_new(PANGO_WEIGHT_BOLD);
    weight->start_index = (guint)start;
    weight->end_index = (guint)(start + length);
    pango_attr_list_insert(data, weight);
}

static void display_name(DrillGtkTable *table, GtkCellRenderer *text, const char *name,
                         const DrillRow *row) {
    PangoAttrList *attributes = NULL;
    if (row && table->query && drill_gtk_actions_highlight_matches(table->actions)) {
        attributes = pango_attr_list_new();
        if (table->apps && !row->registered_app)
            drill_highlight_app_spans(table->query, name, attributes, bold_span);
        else
            drill_highlight_spans(table->query, name, attributes, bold_span);
    }
    g_object_set(text, "text", name, "attributes", attributes, NULL);
    if (attributes)
        pango_attr_list_unref(attributes);
}

static void display_icon(DrillGtkTable *table, GtkCellRenderer *cell, uint64_t id,
                         const DrillRow *row, gboolean synthetic, gboolean large) {
    if (synthetic) {
        g_object_set(cell, "icon-name", "folder", "stock-size", GTK_ICON_SIZE_DND, NULL);
    } else {
        GdkPixbuf *icon = row ? drill_gtk_row_icon(table->actions, table->model, id, row, large) : NULL;
        g_object_set(cell, "icon-name", NULL, "pixbuf", icon, NULL);
        g_clear_object(&icon);
    }
}

static void display_cell(GtkTreeViewColumn *column, GtkCellRenderer *cell,
                         GtkTreeModel *model, GtkTreeIter *iter, gpointer data) {
    DrillGtkTable *table = data;
    uint64_t id = iter_id(table, model, iter);
    DrillRow row;
    bool found = id && drill_row(table->model, id, &row);
    bool hierarchy = model == GTK_TREE_MODEL(table->hierarchy);
    gboolean striped = FALSE;
    if (!hierarchy && table->mode == DRILL_GTK_TABLE) {
        int index;
        gtk_tree_model_get(model, iter, 0, &index, -1);
        striped = (index & 1) && !gtk_tree_selection_iter_is_selected(
            gtk_tree_view_get_selection(table->flat), iter);
    }
    g_object_set(cell, "cell-background-rgba", &table->alternate,
                 "cell-background-set", striped, NULL);
    if (GTK_IS_CELL_RENDERER_PIXBUF(cell)) {
        display_icon(table, cell, id, found ? &row : NULL, hierarchy && !id, FALSE);
    } else {
        unsigned field = GPOINTER_TO_UINT(g_object_get_data(G_OBJECT(column), "drill-column"));
        if (field == 0) {
            g_autofree char *ancestor = NULL;
            if (hierarchy && !found)
                gtk_tree_model_get(model, iter, NODE_NAME, &ancestor, -1);
            display_name(table, cell, found ? row.cells[0] : (ancestor ? ancestor : ""), found ? &row : NULL);
        } else {
            g_object_set(cell, "text", found ? row.cells[field] : "", NULL);
        }
    }
}

// Retain GtkCellRendererText's complete name and attributes for GtkIconView's
// accessibility while painting with Pango's two-line ellipsizing.
typedef struct { GtkCellRendererText parent; } DrillGridLabel;
typedef struct { GtkCellRendererTextClass parent; } DrillGridLabelClass;
G_DEFINE_TYPE(DrillGridLabel, drill_grid_label, GTK_TYPE_CELL_RENDERER_TEXT)

static void grid_label_render(GtkCellRenderer *cell, cairo_t *cr, GtkWidget *widget,
                              const GdkRectangle *background G_GNUC_UNUSED,
                              const GdkRectangle *area, GtkCellRendererState flags G_GNUC_UNUSED) {
    g_autofree char *name = NULL;
    PangoAttrList *attributes = NULL;
    g_object_get(cell, "text", &name, "attributes", &attributes, NULL);
    g_autoptr(PangoLayout) layout = gtk_widget_create_pango_layout(widget, name);
    pango_layout_set_attributes(layout, attributes);
    if (attributes)
        pango_attr_list_unref(attributes);
    pango_layout_set_single_paragraph_mode(layout, TRUE);
    pango_layout_set_wrap(layout, PANGO_WRAP_WORD_CHAR);
    pango_layout_set_alignment(layout, PANGO_ALIGN_CENTER);
    pango_layout_set_ellipsize(layout, PANGO_ELLIPSIZE_END);
    pango_layout_set_height(layout, -GRID_LABEL_LINES);
    pango_layout_set_width(layout, MAX(1, area->width - 2 * GRID_LABEL_PADDING) * PANGO_SCALE);

    cairo_save(cr);
    gdk_cairo_rectangle(cr, area);
    cairo_clip(cr);
    // GTK applies the native cell style and state before calling this vfunc.
    gtk_render_layout(gtk_widget_get_style_context(widget), cr, area->x + GRID_LABEL_PADDING,
                      area->y + GRID_LABEL_PADDING, layout);
    cairo_restore(cr);
}

static void drill_grid_label_class_init(DrillGridLabelClass *klass) {
    GTK_CELL_RENDERER_CLASS(klass)->render = grid_label_render;
}

static void drill_grid_label_init(DrillGridLabel *label) {
    g_object_set(label, "alignment", PANGO_ALIGN_CENTER, "xalign", 0.5f, "yalign", 0.0f,
                 "wrap-mode", PANGO_WRAP_WORD_CHAR, "wrap-width", GRID_WIDTH - 2 * GRID_LABEL_PADDING,
                 "single-paragraph-mode", TRUE, NULL);
    gtk_cell_renderer_set_padding(GTK_CELL_RENDERER(label), GRID_LABEL_PADDING, GRID_LABEL_PADDING);
}

static void grid_label_style(GtkWidget *grid, GtkCellRenderer *text) {
    PangoContext *context = gtk_widget_get_pango_context(grid);
    PangoFontMetrics *metrics = pango_context_get_metrics(context, NULL, NULL);
    int line_height = PANGO_PIXELS_CEIL(pango_font_metrics_get_ascent(metrics) +
                                        pango_font_metrics_get_descent(metrics));
    pango_font_metrics_unref(metrics);
    gtk_cell_renderer_set_fixed_size(text, GRID_WIDTH, GRID_LABEL_LINES * line_height + 2 * GRID_LABEL_PADDING);
}

static void grid_cell(GtkCellLayout *layout G_GNUC_UNUSED, GtkCellRenderer *cell,
                      GtkTreeModel *model, GtkTreeIter *iter, gpointer data) {
    DrillGtkTable *table = data;
    int index;
    gtk_tree_model_get(model, iter, 0, &index, -1);
    uint64_t id = drill_row_id(table->model, index);
    DrillRow row;
    bool found = id && drill_row(table->model, id, &row);
    bool visible = index >= table->grid_first && index <= table->grid_last;
    // GtkIconView measures every tile. Start icon lookups and map match spans
    // only for visible tiles; both renderers have a fixed footprint.
    if (GTK_IS_CELL_RENDERER_PIXBUF(cell))
        display_icon(table, cell, id, visible && found ? &row : NULL, FALSE, TRUE);
    else
        display_name(table, cell, found ? row.cells[0] : "", visible && found ? &row : NULL);
}

static gboolean grid_draw(GtkWidget *grid, cairo_t *cr G_GNUC_UNUSED, DrillGtkTable *table) {
    g_autoptr(GtkTreePath) first = NULL, last = NULL;
    if (gtk_icon_view_get_visible_range(GTK_ICON_VIEW(grid), &first, &last)) {
        table->grid_first = gtk_tree_path_get_indices(first)[0];
        table->grid_last = gtk_tree_path_get_indices(last)[0];
    } else {
        table->grid_first = 0;
        table->grid_last = -1;
    }
    drill_gtk_actions_grid_visible(table->actions, (guint)(table->grid_last - table->grid_first + 1));
    return FALSE;
}

static void sort_clicked(GtkTreeViewColumn *column, DrillGtkTable *table) {
    int field = GPOINTER_TO_INT(g_object_get_data(G_OBJECT(column), "drill-column"));
    if (table->sort_column >= 0)
        gtk_tree_view_column_set_sort_indicator(gtk_tree_view_get_column(table->flat, table->sort_column), FALSE);
    table->ascending = field != table->sort_column || !table->ascending;
    table->sort_column = field;
    gtk_tree_view_column_set_sort_order(column, table->ascending ? GTK_SORT_ASCENDING : GTK_SORT_DESCENDING);
    gtk_tree_view_column_set_sort_indicator(column, TRUE);
    drill_sort(table->model, field);
    // Sorting changes which file occupies each GTK position before the next timer.
    DrillState state = drill_tick(table->model);
    drill_gtk_table_update(table, &state);
}

static void add_column(DrillGtkTable *table, GtkTreeView *view, unsigned field,
                       const char *title, int width, int minimum) {
    GtkTreeViewColumn *column = gtk_tree_view_column_new();
    g_object_set_data(G_OBJECT(column), "drill-column", GUINT_TO_POINTER(field));
    gtk_tree_view_column_set_title(column, title);
    gtk_tree_view_column_set_sizing(column, GTK_TREE_VIEW_COLUMN_FIXED);
    gtk_tree_view_column_set_fixed_width(column, width);
    gtk_tree_view_column_set_min_width(column, minimum);
    gtk_tree_view_column_set_resizable(column, view == table->flat);
    gtk_tree_view_column_set_expand(column, field < 2);
    if (field == 0) {
        GtkCellRenderer *icon = gtk_cell_renderer_pixbuf_new();
        gtk_cell_renderer_set_fixed_size(icon, 42, 36);
        gtk_tree_view_column_pack_start(column, icon, FALSE);
        gtk_tree_view_column_set_cell_data_func(column, icon, display_cell, table, NULL);
    }
    GtkCellRenderer *text = gtk_cell_renderer_text_new();
    g_object_set(text, "ellipsize", field == 1 ? PANGO_ELLIPSIZE_MIDDLE : PANGO_ELLIPSIZE_END,
                 "xpad", 5u, NULL);
    gtk_tree_view_column_pack_start(column, text, TRUE);
    gtk_tree_view_column_set_cell_data_func(column, text, display_cell, table, NULL);
    if (field >= 2)
        table->metadata[field - 2] = text;
    if (view == table->flat) {
        gtk_tree_view_column_set_clickable(column, TRUE);
        g_signal_connect(column, "clicked", G_CALLBACK(sort_clicked), table);
    }
    gtk_tree_view_append_column(view, column);
}

static TreeEntry *tree_entry(DrillGtkTable *table, GtkTreeIter *iter) {
    uint64_t id;
    gtk_tree_model_get(GTK_TREE_MODEL(table->hierarchy), iter, NODE_ID, &id, -1);
    return g_hash_table_lookup(table->nodes, &id);
}

static bool expand_tree_node(DrillGtkTable *table, TreeEntry *entry) {
    if (entry->collapsed)
        return false;
    g_autoptr(GtkTreePath) path = gtk_tree_model_get_path(GTK_TREE_MODEL(table->hierarchy), &entry->iter);
    return gtk_tree_view_expand_row(table->tree, path, FALSE);
}

static gboolean tree_test_collapse(GtkTreeView *view G_GNUC_UNUSED, GtkTreeIter *iter G_GNUC_UNUSED,
                                   GtkTreePath *path, DrillGtkTable *table) {
    // GTK may select the collapsing parent before it emits row-collapsed.
    // Keep the result ID while its native caret represents disclosure only.
    table->collapsing_tree = true;
    if (!table->hidden_tree_selection) {
        g_autoptr(GtkTreePath) selected = selected_path(table);
        if (selected && gtk_tree_path_is_ancestor(path, selected))
            table->hidden_tree_selection = path_id(table, selected, false);
    }
    return FALSE;
}

static void tree_row_collapsed(GtkTreeView *view G_GNUC_UNUSED, GtkTreeIter *iter,
                               GtkTreePath *path G_GNUC_UNUSED, DrillGtkTable *table) {
    TreeEntry *entry = tree_entry(table, iter);
    if (entry)
        entry->collapsed = true;
    table->collapsing_tree = false;
    if (drill_gtk_table_hides_selection(table))
        drill_gtk_actions_select(table->actions, 0);
}

static void restore_disclosed_selection(DrillGtkTable *table, GtkTreePath *branch) {
    if (!drill_gtk_table_hides_selection(table))
        return;
    TreeEntry *entry = g_hash_table_lookup(table->result_nodes, &table->hidden_tree_selection);
    if (!entry)
        return;

    g_autoptr(GtkTreePath) path = gtk_tree_model_get_path(GTK_TREE_MODEL(table->hierarchy), &entry->iter);
    if (!gtk_tree_path_is_ancestor(branch, path))
        return;
    g_autoptr(GtkTreePath) parent = gtk_tree_path_copy(path);
    while (gtk_tree_path_up(parent) && gtk_tree_path_get_depth(parent) > 0) {
        if (!gtk_tree_view_row_expanded(table->tree, parent))
            return;
    }
    uint64_t id = table->hidden_tree_selection;
    table->hidden_tree_selection = 0;
    bool applying = table->applying;
    table->applying = true;
    select_path(table, path);
    table->applying = applying;
    drill_gtk_actions_select(table->actions, id);
}

static void tree_row_expanded(GtkTreeView *view G_GNUC_UNUSED, GtkTreeIter *iter,
                              GtkTreePath *path, DrillGtkTable *table) {
    TreeEntry *entry = tree_entry(table, iter);
    if (!entry)
        return;
    entry->collapsed = false;
    if (table->expanding_tree)
        return;

    // Descendants added while this branch was closed have never been visible.
    // Restore their automatic disclosure, except where the user closed a row.
    table->expanding_tree = true;
    GQueue branches = G_QUEUE_INIT;
    g_queue_push_tail(&branches, entry);
    GtkTreeModel *model = GTK_TREE_MODEL(table->hierarchy);
    while ((entry = g_queue_pop_head(&branches))) {
        GtkTreeIter child;
        if (!gtk_tree_model_iter_children(model, &child, &entry->iter))
            continue;
        do {
            if (gtk_tree_model_iter_has_child(model, &child)) {
                TreeEntry *branch = tree_entry(table, &child);
                if (branch && expand_tree_node(table, branch))
                    g_queue_push_tail(&branches, branch);
            }
        } while (gtk_tree_model_iter_next(model, &child));
    }
    table->expanding_tree = false;
    restore_disclosed_selection(table, path);
}

static void connect_input(DrillGtkTable *table, GtkWidget *view, const char *name) {
    atk_object_set_name(gtk_widget_get_accessible(view), name);
    gtk_widget_set_has_tooltip(view, TRUE);
    g_signal_connect(view, "query-tooltip", G_CALLBACK(tooltip), table);
    g_signal_connect(view, "popup-menu", G_CALLBACK(keyboard_popup), table);
    g_signal_connect(view, "button-press-event", G_CALLBACK(button_press), table);
    g_signal_connect(view, "key-press-event", G_CALLBACK(view_key), table);
    // Observe the first press before GTK activates the item. A streamed insert
    // can move a different result under the pointer between the two clicks.
    GtkGesture *click = gtk_gesture_multi_press_new(view);
    gtk_event_controller_set_propagation_phase(GTK_EVENT_CONTROLLER(click), GTK_PHASE_CAPTURE);
    g_signal_connect(click, "pressed", G_CALLBACK(capture_press), table);
    g_object_set_data_full(G_OBJECT(view), "drill-click", click, g_object_unref);
    if (GTK_IS_TREE_VIEW(view)) {
        GtkTreeView *tree = GTK_TREE_VIEW(view);
        gtk_tree_view_set_enable_search(tree, FALSE);
        gtk_tree_view_set_fixed_height_mode(tree, TRUE);
        g_signal_connect(view, "row-activated", G_CALLBACK(row_activated), table);
        g_signal_connect(gtk_tree_view_get_selection(tree), "changed", G_CALLBACK(tree_selection_changed), table);
    } else {
        g_signal_connect(view, "item-activated", G_CALLBACK(item_activated), table);
        g_signal_connect(view, "selection-changed", G_CALLBACK(changed_selection), table);
    }
    GtkWidget *scroll = gtk_scrolled_window_new(NULL, NULL);
    gtk_scrolled_window_set_policy(GTK_SCROLLED_WINDOW(scroll), GTK_POLICY_AUTOMATIC, GTK_POLICY_AUTOMATIC);
    gtk_scrolled_window_set_shadow_type(GTK_SCROLLED_WINDOW(scroll), GTK_SHADOW_IN);
    gtk_container_add(GTK_CONTAINER(scroll), view);
    gtk_container_add(GTK_CONTAINER(table->stack), scroll);
}

DrillGtkTable *drill_gtk_table_new(GtkTreeView *view, GtkWidget *entry,
                                  DrillModel *model, DrillGtkActions *actions) {
    DrillGtkTable *table = g_new0(DrillGtkTable, 1);
    table->model = model;
    table->actions = actions;
    table->entry = entry;
    table->flat = view;
    table->grid = GTK_ICON_VIEW(gtk_icon_view_new());
    table->tree = GTK_TREE_VIEW(gtk_tree_view_new());
    table->stack = gtk_stack_new();
    table->sort_column = -1;
    table->grid_last = -1;
    table->tree_revision = table->tree_order_revision = UINT64_MAX;
    // GTK maintains the native positions and selected paths. Renderers resolve
    // each position using the current order in the Rust result model.
    table->positions = gtk_list_store_new(1, G_TYPE_INT);
    table->hierarchy = gtk_tree_store_new(3, G_TYPE_UINT64, G_TYPE_UINT64, G_TYPE_STRING);
    table->nodes = g_hash_table_new_full(g_int64_hash, g_int64_equal, NULL, g_free);
    table->result_nodes = g_hash_table_new(g_int64_hash, g_int64_equal);
    gtk_tree_view_set_model(view, GTK_TREE_MODEL(table->positions));
    gtk_tree_view_set_model(table->tree, GTK_TREE_MODEL(table->hierarchy));
    gtk_tree_view_set_headers_visible(table->tree, FALSE);
    add_column(table, view, 0, "Name", 208, 80);
    add_column(table, view, 1, "Path", 211, 80);
    add_column(table, view, 2, "Size", 77, 52);
    add_column(table, view, 3, "Date", 166, 90);
    add_column(table, table->tree, 0, "Name", 300, 80);
    GtkCellLayout *grid = GTK_CELL_LAYOUT(table->grid);
    GtkCellRenderer *icon = gtk_cell_renderer_pixbuf_new();
    GtkCellRenderer *text = g_object_new(drill_grid_label_get_type(), NULL);
    gtk_icon_view_set_selection_mode(table->grid, GTK_SELECTION_SINGLE);
    gtk_icon_view_set_item_width(table->grid, GRID_WIDTH);
    gtk_icon_view_set_item_padding(table->grid, 3);
    gtk_icon_view_set_spacing(table->grid, 4);
    gtk_icon_view_set_row_spacing(table->grid, 6);
    gtk_icon_view_set_column_spacing(table->grid, 6);
    gtk_cell_renderer_set_fixed_size(icon, GRID_WIDTH, DRILL_THUMBNAIL_SIDE);
    grid_label_style(GTK_WIDGET(table->grid), text);
    g_signal_connect_object(table->grid, "style-updated", G_CALLBACK(grid_label_style), text, 0);
    gtk_cell_layout_pack_start(grid, icon, FALSE);
    gtk_cell_layout_pack_start(grid, text, FALSE);
    gtk_cell_layout_set_cell_data_func(grid, icon, grid_cell, table, NULL);
    gtk_cell_layout_set_cell_data_func(grid, text, grid_cell, table, NULL);
    g_signal_connect(table->grid, "draw", G_CALLBACK(grid_draw), table);
    connect_input(table, GTK_WIDGET(view), "Search results");
    connect_input(table, GTK_WIDGET(table->grid), "Search results grid");
    connect_input(table, GTK_WIDGET(table->tree), "Search results tree");
    g_signal_connect(table->tree, "test-collapse-row", G_CALLBACK(tree_test_collapse), table);
    g_signal_connect(table->tree, "row-expanded", G_CALLBACK(tree_row_expanded), table);
    g_signal_connect(table->tree, "row-collapsed", G_CALLBACK(tree_row_collapsed), table);
    g_signal_connect(view, "style-updated", G_CALLBACK(style_updated), table);
    style_updated(GTK_WIDGET(view), table);
    drill_gtk_table_display_changed(table);
    return table;
}

GtkWidget *drill_gtk_table_widget(DrillGtkTable *table) {
    return table->stack;
}

void drill_gtk_table_free(DrillGtkTable *table) {
    drill_highlight_free(table->query);
    g_hash_table_unref(table->result_nodes);
    g_hash_table_unref(table->nodes);
    g_object_unref(table->positions);
    g_object_unref(table->hierarchy);
    g_free(table);
}

void drill_gtk_table_query(DrillGtkTable *table, const char *query, bool apps) {
    drill_highlight_free(table->query);
    table->query = drill_highlight_prepare(query);
    table->apps = apps;
    table->applying = true;
    gtk_tree_store_clear(table->hierarchy);
    g_hash_table_remove_all(table->result_nodes);
    g_hash_table_remove_all(table->nodes);
    table->tree_revision = table->tree_order_revision = UINT64_MAX;
    table->tree_nodes = table->tree_rows = 0;
    table->selection = table->hidden_tree_selection = 0;
    table->roots = (TreeSiblings){0};
    table->grid_last = -1;
    table->first_press = 0;
    table->applying = false;
}

static void set_tree_result(DrillGtkTable *table, TreeEntry *entry, const DrillTreeNode *node) {
    if (entry->row_id)
        g_hash_table_remove(table->result_nodes, &entry->row_id);
    entry->row_id = node->row_id;
    if (entry->row_id)
        g_hash_table_insert(table->result_nodes, &entry->row_id, entry);
    gtk_tree_store_set(table->hierarchy, &entry->iter, NODE_ID, node->id,
                       NODE_ROW, node->row_id, NODE_NAME, node->name, -1);
}

static void free_sibling_order(gpointer data) {
    SiblingOrder *order = data;
    g_array_unref(order->indices);
    g_free(order);
}

static void record_sibling_order(GHashTable *orders, TreeEntry *parent, TreeSiblings *siblings,
                                 TreeEntry *entry) {
    SiblingOrder *order = g_hash_table_lookup(orders, parent);
    if (!order) {
        order = g_new0(SiblingOrder, 1);
        order->indices = g_array_sized_new(FALSE, FALSE, sizeof(gint), siblings->count);
        order->siblings = siblings;
        g_hash_table_insert(orders, parent, order);
    }
    gint destination = (gint)order->indices->len;
    if (destination != entry->sibling_index)
        order->changed = true;
    g_array_append_val(order->indices, entry->sibling_index);
    entry->sibling_index = destination;
    order->last = entry;
}

static void reorder_siblings(gpointer key, gpointer value, gpointer data) {
    TreeEntry *parent = key;
    SiblingOrder *order = value;
    DrillGtkTable *table = data;
    if (order->changed)
        gtk_tree_store_reorder(table->hierarchy, parent ? &parent->iter : NULL,
                               (gint *)order->indices->data);
    order->siblings->last = order->last;
}

static void place_tree_node(DrillGtkTable *table, const DrillTreeNode *node, GHashTable *orders) {
    TreeEntry *parent = node->parent_id ? g_hash_table_lookup(table->nodes, &node->parent_id) : NULL;
    TreeSiblings *siblings = parent ? &parent->children : &table->roots;
    TreeEntry *entry = g_hash_table_lookup(table->nodes, &node->id);
    if (!entry) {
        entry = g_new0(TreeEntry, 1);
        entry->id = node->id;
        entry->sibling_index = siblings->count++;
        GtkTreeIter *previous = siblings->last ? &siblings->last->iter : NULL;
        gtk_tree_store_insert_after(table->hierarchy, &entry->iter, parent ? &parent->iter : NULL, previous);
        siblings->last = entry;
        g_hash_table_insert(table->nodes, &entry->id, entry);
        set_tree_result(table, entry, node);
        if (parent && siblings->count == 1)
            expand_tree_node(table, parent);
    } else if (entry->row_id != node->row_id) {
        set_tree_result(table, entry, node);
    }
    if (orders)
        record_sibling_order(orders, parent, siblings, entry);
}

static void update_tree(DrillGtkTable *table, size_t rows) {
    uint64_t revision = drill_tree_revision(table->model);
    if (table->tree_revision == revision)
        return;

    uint64_t order = drill_tree_order_revision(table->model);
    bool reorder = order != table->tree_order_revision;
    g_autoptr(GHashTable) orders = reorder && table->tree_nodes
        ? g_hash_table_new_full(g_direct_hash, g_direct_equal, NULL, free_sibling_order) : NULL;
    size_t count = drill_tree_node_count(table->model);
    for (size_t i = reorder ? 0 : table->tree_nodes; i < count; ++i) {
        DrillTreeNode node;
        if (drill_tree_node(table->model, i, &node))
            place_tree_node(table, &node, orders);
    }
    if (orders)
        g_hash_table_foreach(orders, reorder_siblings, table);
    // A folder already shown for its descendants can become an actionable
    // result. New flat rows are visited in delivery order independently of sort.
    for (size_t i = reorder ? rows : table->tree_rows; i < rows; ++i) {
        DrillTreeNode node;
        if (drill_tree_row_node(table->model, i, &node)) {
            TreeEntry *entry = g_hash_table_lookup(table->nodes, &node.id);
            if (entry && entry->row_id != node.row_id)
                set_tree_result(table, entry, &node);
        }
    }
    table->tree_nodes = count;
    table->tree_rows = rows;
    table->tree_revision = revision;
    table->tree_order_revision = order;
}

static void update_positions(DrillGtkTable *table, int count) {
    GtkTreeIter iter;
    if (count == 0 && table->count > 0) {
        gtk_list_store_clear(table->positions);
    } else if (count < table->count &&
               gtk_tree_model_iter_nth_child(GTK_TREE_MODEL(table->positions), &iter, NULL, count)) {
        while (gtk_list_store_remove(table->positions, &iter)) {}
    }
    for (int i = table->count; i < count; ++i)
        gtk_list_store_insert_with_values(table->positions, &iter, -1, 0, i, -1);
    table->count = count;
}

static void update_selection(DrillGtkTable *table, int position) {
    g_autoptr(GtkTreePath) current = selected_path(table);
    uint64_t selected = position < 0 ? 0 : drill_row_id(table->model, position);
    table->selection = selected;
    if (table->mode == DRILL_GTK_TREE) {
        if (selected && selected == table->hidden_tree_selection)
            return;
        table->hidden_tree_selection = 0;
    }
    if (path_id(table, current, false) == selected)
        return;
    g_autoptr(GtkTreePath) path = NULL;
    if (table->mode == DRILL_GTK_TREE) {
        TreeEntry *entry = g_hash_table_lookup(table->result_nodes, &selected);
        if (entry) {
            path = gtk_tree_model_get_path(GTK_TREE_MODEL(table->hierarchy), &entry->iter);
            g_autoptr(GtkTreePath) parent = gtk_tree_path_copy(path);
            if (gtk_tree_path_up(parent) && gtk_tree_path_get_depth(parent) > 0)
                gtk_tree_view_expand_to_path(table->tree, parent);
        }
    } else if (selected) {
        path = gtk_tree_path_new_from_indices(position, -1);
    }
    select_path(table, path);
}

static void redraw_visible(DrillGtkTable *table, bool grid_rows_changed) {
    GtkWidget *view = drill_gtk_table_view(table);
    g_autoptr(GtkTreePath) first = NULL, last = NULL;
    GtkTreeModel *positions = GTK_TREE_MODEL(table->positions);
    // A sorted insert can replace an existing cell without changing its GTK
    // position. Refresh the visible accessibility cells as well as the paint.
    if (table->mode == DRILL_GTK_GRID) {
        if (grid_rows_changed && table->grid_last >= table->grid_first) {
            first = gtk_tree_path_new_from_indices(table->grid_first, -1);
            last = gtk_tree_path_new_from_indices(table->grid_last, -1);
        }
    } else if (table->mode != DRILL_GTK_TREE) {
        gtk_tree_view_get_visible_range(table->flat, &first, &last);
    }
    if (first && last) {
        GtkTreeIter iter;
        while (gtk_tree_path_compare(first, last) <= 0 && gtk_tree_model_get_iter(positions, &iter, first)) {
            gtk_tree_model_row_changed(positions, first, &iter);
            gtk_tree_path_next(first);
        }
    }
    gtk_widget_queue_draw(view);
}

void drill_gtk_table_update(DrillGtkTable *table, const DrillState *state) {
    table->applying = true;
    int count = MIN(state->count, (size_t)G_MAXINT);
    if (table->mode == DRILL_GTK_TREE)
        update_tree(table, state->count);
    else
        update_positions(table, count);
    bool grid_rows_changed = false;
    if (table->mode == DRILL_GTK_GRID) {
        uint64_t revision = drill_tree_revision(table->model);
        if (gtk_icon_view_get_model(table->grid))
            grid_rows_changed = table->grid_revision != revision;
        else
            gtk_icon_view_set_model(table->grid, GTK_TREE_MODEL(table->positions));
        table->grid_revision = revision;
    }
    int position = state->selected_index >= 0 && state->selected_index < count ? (int)state->selected_index : -1;
    update_selection(table, position);
    redraw_visible(table, grid_rows_changed);
    table->applying = false;
}

void drill_gtk_table_set_mode(DrillGtkTable *table, DrillGtkViewMode mode) {
    if (table->mode == mode)
        return;
    GtkWidget *previous = drill_gtk_table_view(table);
    bool focused = gtk_window_get_focus(GTK_WINDOW(gtk_widget_get_toplevel(previous))) == previous;
    table->applying = true;
    if (table->mode == DRILL_GTK_GRID)
        gtk_icon_view_set_model(table->grid, NULL);
    table->mode = mode;
    table->grid_last = -1;
    table->first_press = 0;
    gtk_tree_view_set_headers_visible(table->flat, mode == DRILL_GTK_TABLE);
    for (int i = 1; i < 4; ++i)
        gtk_tree_view_column_set_visible(gtk_tree_view_get_column(table->flat, i), mode == DRILL_GTK_TABLE);
    GtkWidget *view = drill_gtk_table_view(table);
    drill_gtk_actions_set_view(table->actions, view);
    gtk_stack_set_visible_child(GTK_STACK(table->stack), gtk_widget_get_parent(view));
    if (focused && view != previous)
        gtk_widget_grab_focus(view);
    table->applying = false;
}

void drill_gtk_table_display_changed(DrillGtkTable *table) {
    gboolean mono = drill_gtk_actions_monospaced_metadata(table->actions);
    for (guint i = 0; i < G_N_ELEMENTS(table->metadata); ++i) {
        g_object_set(table->metadata[i], "family", "Monospace", "family-set", mono,
                     "xalign", mono ? 1.0f : 0.0f, NULL);
    }
    redraw_visible(table, false);
}
