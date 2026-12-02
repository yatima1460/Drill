/* The native control owns disclosure, keyboard navigation, and accessibility.
 * Slots track stable model nodes independently of their current display order. */
struct DrillTreeSlot {
    HTREEITEM item, last_child;
    size_t rank, last_existing_rank, next_default;
    uint64_t row;
    bool sort_children, default_opened, default_queued;
    DrillTreeQueue waiting_for_open;
};

static DrillTreeSlot *tree_slot(const DrillWindow *ui, HTREEITEM item) {
    TVITEMW info = {0};
    info.mask = TVIF_PARAM;
    info.hItem = item;
    if (!item || !TreeView_GetItem(ui->tree, &info) || info.lParam <= 0 ||
        (size_t)info.lParam > ui->tree_capacity) return NULL;
    return &ui->tree_slots[info.lParam];
}

static int selected_tree_index(const DrillWindow *ui) {
    // The automatic caret on a collapsed branch is for disclosure only.
    if (ui->tree_hidden_id && ui->tree_hidden_id == ui->selected_id) return -1;
    DrillTreeSlot *slot = tree_slot(ui, TreeView_GetSelection(ui->tree));
    size_t index = slot && slot->row ? drill_row_index(ui->model, slot->row) : SIZE_MAX;
    return index <= INT_MAX ? (int)index : -1;
}

static HTREEITEM tree_row_item(const DrillWindow *ui, uint64_t row) {
    if (!row || row < ui->tree_first_row || row - ui->tree_first_row >= ui->tree_row_count) return NULL;
    return ui->tree_rows[row - ui->tree_first_row];
}

static bool tree_expanded(const DrillWindow *ui, HTREEITEM item) {
    return (TreeView_GetItemState(ui->tree, item, TVIS_EXPANDED) & TVIS_EXPANDED) != 0;
}

static HTREEITEM collapsed_tree_ancestor(const DrillWindow *ui, HTREEITEM item) {
    for (HTREEITEM parent = TreeView_GetParent(ui->tree, item); parent;
         parent = TreeView_GetParent(ui->tree, parent)) {
        if (!tree_expanded(ui, parent)) return parent;
    }
    return NULL;
}

static bool tree_item_displayable(const DrillWindow *ui, HTREEITEM item) {
    return !collapsed_tree_ancestor(ui, item);
}

static bool tree_descends_from(const DrillWindow *ui, HTREEITEM item, HTREEITEM ancestor) {
    for (HTREEITEM parent = TreeView_GetParent(ui->tree, item); parent;
         parent = TreeView_GetParent(ui->tree, parent)) {
        if (parent == ancestor) return true;
    }
    return false;
}

static void remember_hidden_tree_selection(DrillWindow *ui, DrillTreeSlot *caret) {
    HTREEITEM selected = tree_row_item(ui, ui->selected_id);
    bool keep = ui->tree_hidden_id && ui->tree_hidden_id == ui->selected_id;
    ui->tree_hidden_id = (keep || (caret && !caret->row)) && selected && !tree_item_displayable(ui, selected) ?
                         ui->selected_id : 0;
}

static void prepare_tree_collapse(DrillWindow *ui, HTREEITEM item) {
    if (ui->syncing || ui->view != MENU_TREE) return;
    HTREEITEM selected = tree_row_item(ui, ui->selected_id);
    if (selected && tree_descends_from(ui, selected, item)) {
        ui->tree_collapsing = item;
        ui->tree_hidden_id = ui->selected_id;
    }
}

static void append_tree_defaults(DrillWindow *ui, DrillTreeQueue *queue, DrillTreeQueue entries) {
    if (!entries.first) return;
    if (queue->last) ui->tree_slots[queue->last].next_default = entries.first;
    else queue->first = entries.first;
    queue->last = entries.last;
}

static void confirm_tree_open(DrillWindow *ui, DrillTreeSlot *slot) {
    slot->default_opened = true;
    append_tree_defaults(ui, &ui->tree_defaults, slot->waiting_for_open);
    slot->waiting_for_open = (DrillTreeQueue){0};
}

static void apply_tree_defaults(DrillWindow *ui);

static void show_tree_row(DrillWindow *ui, uint64_t row) {
    ui->tree_hidden_id = 0;
    HTREEITEM item = tree_row_item(ui, row);
    bool syncing = ui->syncing;
    ui->syncing = true;
    TreeView_SelectItem(ui->tree, item);
    if (item) {
        TreeView_EnsureVisible(ui->tree, item);
        // Revealing a selected path can expand ancestors while disclosure
        // notifications are suppressed. Wake only branches attached to that path.
        bool released = false;
        for (HTREEITEM parent = TreeView_GetParent(ui->tree, item); parent;
             parent = TreeView_GetParent(ui->tree, parent)) {
            DrillTreeSlot *slot = tree_slot(ui, parent);
            if (slot && tree_expanded(ui, parent)) {
                released |= slot->waiting_for_open.first != 0;
                confirm_tree_open(ui, slot);
            }
        }
        if (released) apply_tree_defaults(ui);
    }
    ui->syncing = syncing;
}

static void tree_disclosure_changed(DrillWindow *ui, HTREEITEM item) {
    if (ui->syncing || ui->view != MENU_TREE) return;
    if (item == ui->tree_collapsing) ui->tree_collapsing = NULL;
    if (item && tree_expanded(ui, item)) {
        DrillTreeSlot *slot = tree_slot(ui, item);
        if (slot) confirm_tree_open(ui, slot);
        if (ui->tree_defaults.first) {
            ui->syncing = true;
            apply_tree_defaults(ui);
            ui->syncing = false;
        }
    }
    HTREEITEM selected = tree_row_item(ui, ui->selected_id);
    if (!selected) return;
    if (!tree_item_displayable(ui, selected)) {
        remember_hidden_tree_selection(ui, tree_slot(ui, TreeView_GetSelection(ui->tree)));
    } else if (ui->tree_hidden_id == ui->selected_id) {
        // The entire path is now expanded. Selecting an already exposed item
        // does not change any other branch's disclosure state.
        ui->syncing = true;
        show_tree_row(ui, ui->selected_id);
        ui->syncing = false;
    }
}

static void show_tree_selection(DrillWindow *ui, int index) {
    show_tree_row(ui, id_at(ui, index));
}

static HTREEITEM next_tree_result_candidate(const DrillWindow *ui, HTREEITEM item) {
    if (!item) return TreeView_GetRoot(ui->tree);
    if (tree_expanded(ui, item)) {
        HTREEITEM child = TreeView_GetChild(ui->tree, item);
        if (child) return child;
    }
    for (; item; item = TreeView_GetParent(ui->tree, item)) {
        HTREEITEM sibling = TreeView_GetNextSibling(ui->tree, item);
        if (sibling) return sibling;
    }
    return NULL;
}

static HTREEITEM previous_tree_result_candidate(const DrillWindow *ui, HTREEITEM item) {
    if (!item) return NULL;
    HTREEITEM sibling = TreeView_GetPrevSibling(ui->tree, item);
    if (!sibling) return TreeView_GetParent(ui->tree, item);
    while (tree_expanded(ui, sibling)) {
        DrillTreeSlot *slot = tree_slot(ui, sibling);
        if (!slot || !slot->last_child) break;
        sibling = slot->last_child;
    }
    return sibling;
}

static void choose_visible_tree_row(DrillWindow *ui, bool down) {
    bool started_at_result = selected_tree_index(ui) >= 0;
    HTREEITEM (*step)(const DrillWindow *, HTREEITEM) =
        down ? next_tree_result_candidate : previous_tree_result_candidate;
    // TVGN_NEXTVISIBLE and TVGN_PREVIOUSVISIBLE can depend on the viewport.
    // Walk the expanded hierarchy before asking the control to scroll.
    for (HTREEITEM item = step(ui, TreeView_GetSelection(ui->tree)); item; item = step(ui, item)) {
        DrillTreeSlot *slot = tree_slot(ui, item);
        if (!slot || !slot->row) continue;
        select_row(ui, slot->row);
        ui->syncing = true;
        show_tree_row(ui, slot->row);
        ui->syncing = false;
        return;
    }
    if (!down && started_at_result) choose_index(ui, -1);
}

static void reset_tree(DrillWindow *ui) {
    bool syncing = ui->syncing;
    ui->syncing = true;
    TreeView_DeleteAllItems(ui->tree);
    free(ui->tree_slots);
    free(ui->tree_rows);
    ui->tree_slots = NULL;
    ui->tree_rows = NULL;
    ui->tree_capacity = 0;
    ui->tree_defaults = (DrillTreeQueue){0};
    ui->tree_node_count = 0;
    ui->tree_row_capacity = 0;
    ui->tree_row_count = 0;
    ui->tree_base = 0;
    ui->tree_first_row = 0;
    ui->tree_hidden_id = 0;
    ui->tree_collapsing = NULL;
    ui->tree_revision = 0;
    ui->tree_order_revision = 0;
    ui->syncing = syncing;
}

static bool reserve_tree(DrillWindow *ui, size_t count, size_t rows) {
    if (count > ui->tree_capacity) {
        size_t capacity = max(count, max(64, ui->tree_capacity * 2));
        if (capacity >= SIZE_MAX / sizeof(*ui->tree_slots)) return false;
        DrillTreeSlot *slots = realloc(ui->tree_slots, (capacity + 1) * sizeof(*slots));
        if (!slots) return false;
        size_t start = ui->tree_capacity ? ui->tree_capacity + 1 : 0;
        memset(slots + start, 0, (capacity + 1 - start) * sizeof(*slots));
        ui->tree_slots = slots;
        ui->tree_capacity = capacity;
    }
    if (rows > ui->tree_row_capacity) {
        size_t capacity = max(rows, max(64, ui->tree_row_capacity * 2));
        if (capacity > SIZE_MAX / sizeof(*ui->tree_rows)) return false;
        HTREEITEM *items = realloc(ui->tree_rows, capacity * sizeof(*items));
        if (!items) return false;
        ui->tree_rows = items;
        ui->tree_row_capacity = capacity;
    }
    return true;
}

static int CALLBACK compare_tree_rank(LPARAM left, LPARAM right, LPARAM context) {
    const DrillTreeSlot *slots = (const DrillTreeSlot *)context;
    return slots[left].rank < slots[right].rank ? -1 : slots[left].rank > slots[right].rank;
}

static size_t tree_key(const DrillWindow *ui, uint64_t id) {
    return id ? (size_t)(id - ui->tree_base + 1) : 0;
}

static void queue_tree_default(DrillWindow *ui, size_t key) {
    DrillTreeSlot *slot = &ui->tree_slots[key];
    if (!key || slot->default_opened || slot->default_queued) return;
    slot->default_queued = true;
    append_tree_defaults(ui, &ui->tree_defaults, (DrillTreeQueue){key, key});
}

static void apply_tree_defaults(DrillWindow *ui) {
    DrillTreeQueue retry = {0};
    while (ui->tree_defaults.first) {
        size_t key = ui->tree_defaults.first;
        DrillTreeSlot *slot = &ui->tree_slots[key];
        ui->tree_defaults.first = slot->next_default;
        if (!ui->tree_defaults.first) ui->tree_defaults.last = 0;
        slot->next_default = 0;
        if (slot->default_opened) {
            slot->default_queued = false;
            continue;
        }
        DrillTreeSlot *blocked = tree_slot(ui, collapsed_tree_ancestor(ui, slot->item));
        if (blocked) {
            // Keep this work dormant until its own ancestor opens.
            append_tree_defaults(ui, &blocked->waiting_for_open, (DrillTreeQueue){key, key});
            continue;
        }
        if (!tree_expanded(ui, slot->item)) TreeView_Expand(ui->tree, slot->item, TVE_EXPAND);
        if (tree_expanded(ui, slot->item)) {
            slot->default_queued = false;
            confirm_tree_open(ui, slot);
        } else {
            // Retry a native failure on the next update, once per batch.
            append_tree_defaults(ui, &retry, (DrillTreeQueue){key, key});
        }
    }
    ui->tree_defaults = retry;
}

static bool set_tree_item(DrillWindow *ui, const DrillTreeNode *node, DrillTreeSlot *slot,
                          DrillTreeSlot *parent) {
    WCHAR *name = win_copy_cell(node->name);
    if (!name) return false;
    TVINSERTSTRUCTW insert = {0};
    insert.item.mask = TVIF_TEXT | TVIF_PARAM | TVIF_IMAGE | TVIF_SELECTEDIMAGE;
    insert.item.pszText = name;
    insert.item.lParam = (LPARAM)tree_key(ui, node->id);
    insert.item.iImage = insert.item.iSelectedImage = I_IMAGECALLBACK;
    slot->row = node->row_id;
    bool ok;
    if (slot->item) {
        insert.item.hItem = slot->item;
        ok = TreeView_SetItem(ui->tree, &insert.item);
    } else {
        insert.hParent = parent->item ? parent->item : TVI_ROOT;
        insert.hInsertAfter = parent->last_child ? parent->last_child : TVI_FIRST;
        slot->item = TreeView_InsertItem(ui->tree, &insert);
        ok = slot->item != NULL;
        if (ok && parent->item) queue_tree_default(ui, tree_key(ui, node->parent_id));
    }
    free(name);
    return ok;
}

static bool update_tree_item(DrillWindow *ui, size_t index, size_t count, bool reordered) {
    DrillTreeNode node;
    if (!drill_tree_node(ui->model, index, &node) || node.id < ui->tree_base) return false;
    size_t key = tree_key(ui, node.id), parent_key = tree_key(ui, node.parent_id);
    if (key > count || parent_key > count) return false;
    DrillTreeSlot *slot = &ui->tree_slots[key], *parent = &ui->tree_slots[parent_key];

    if ((!slot->item || slot->row != node.row_id) && !set_tree_item(ui, &node, slot, parent)) return false;
    if (reordered && slot->rank) {
        if (slot->rank < parent->last_existing_rank) parent->sort_children = true;
        parent->last_existing_rank = slot->rank;
    }
    parent->last_child = slot->item;
    slot->rank = index + 1;
    return true;
}

static bool populate_tree(DrillWindow *ui, size_t count, size_t rows, bool reordered) {
    size_t start = reordered ? 0 : ui->tree_node_count;
    if (reordered) {
        for (size_t i = 0; i <= count; ++i) {
            DrillTreeSlot *slot = &ui->tree_slots[i];
            slot->last_child = NULL;
            slot->last_existing_rank = 0;
            slot->sort_children = false;
        }
    }
    for (size_t i = start; i < count; ++i) {
        if (!update_tree_item(ui, i, count, reordered)) return false;
    }
    // Existing synthetic ancestors can become results while keeping their native item.
    for (size_t i = ui->tree_row_count; i < rows; ++i) {
        DrillTreeNode node;
        if (!drill_tree_row_node(ui->model, i, &node)) return false;
        if (!i) ui->tree_first_row = node.row_id;
        size_t key = tree_key(ui, node.id);
        if (!key || key > count || node.row_id - ui->tree_first_row != i) return false;
        DrillTreeSlot *slot = &ui->tree_slots[key];
        if (!slot->item || (slot->row != node.row_id && !set_tree_item(ui, &node, slot, NULL))) return false;
        ui->tree_rows[i] = slot->item;
    }
    if (reordered) {
        for (size_t i = 0; i <= count; ++i) {
            DrillTreeSlot *slot = &ui->tree_slots[i];
            if (slot->sort_children) {
                TVSORTCB sort = {i ? slot->item : TVI_ROOT, compare_tree_rank, (LPARAM)ui->tree_slots};
                TreeView_SortChildrenCB(ui->tree, &sort, FALSE);
            }
        }
    }
    return true;
}

static void sync_tree(DrillWindow *ui, int rows) {
    uint64_t revision = drill_tree_revision(ui->model);
    if (ui->tree_revision == revision) return;
    size_t count = drill_tree_node_count(ui->model);
    if (!count) {
        reset_tree(ui);
        ui->tree_revision = revision;
        return;
    }
    if (!reserve_tree(ui, count, (size_t)rows)) return;
    bool initial = !ui->tree_node_count;
    if (initial) {
        ui->tree_base = UINT64_MAX;
        for (size_t i = 0; i < count; ++i) {
            DrillTreeNode node;
            if (drill_tree_node(ui->model, i, &node)) ui->tree_base = min(ui->tree_base, node.id);
        }
    }

    uint64_t order = drill_tree_order_revision(ui->model);
    SendMessageW(ui->tree, WM_SETREDRAW, FALSE, 0);
    if (populate_tree(ui, count, (size_t)rows, initial || order != ui->tree_order_revision)) {
        ui->tree_node_count = count;
        ui->tree_row_count = (size_t)rows;
        ui->tree_revision = revision;
        ui->tree_order_revision = order;
    } else {
        reset_tree(ui);
    }
    SendMessageW(ui->tree, WM_SETREDRAW, TRUE, 0);
    // Expand only after the control is visible again. Treat an expansion as
    // complete only once the native control reports the expanded state.
    apply_tree_defaults(ui);
}

static DrillTreeSlot *tree_hit(const DrillWindow *ui, POINT pos) {
    TVHITTESTINFO hit = {0};
    hit.pt = pos;
    HTREEITEM item = TreeView_HitTest(ui->tree, &hit);
    return (hit.flags & TVHT_ONITEM) ? tree_slot(ui, item) : NULL;
}

static void tree_context(DrillWindow *ui, LPARAM coords) {
    POINT pos = {GET_X_LPARAM(coords), GET_Y_LPARAM(coords)};
    DrillTreeSlot *slot;
    if (pos.x == -1 && pos.y == -1) {
        if (selected_tree_index(ui) < 0) return;
        HTREEITEM item = TreeView_GetSelection(ui->tree);
        RECT label;
        if (!item || !TreeView_GetItemRect(ui->tree, item, &label, TRUE)) return;
        slot = tree_slot(ui, item);
        pos.x = label.left;
        pos.y = label.bottom;
        ClientToScreen(ui->tree, &pos);
    } else {
        POINT local = pos;
        ScreenToClient(ui->tree, &local);
        slot = tree_hit(ui, local);
    }
    if (slot && slot->row) {
        uint64_t row = slot->row;
        select_row(ui, row);
        show_tree_row(ui, row);
        drill_win_context(ui->actions, row, pos, ui->apps);
    }
}

static LRESULT tree_notify(DrillWindow *ui, NMHDR *note) {
    switch (note->code) {
    case TVN_SELCHANGEDW:
        if (!ui->syncing) {
            HTREEITEM item = ((NMTREEVIEWW *)note)->itemNew.hItem;
            DrillTreeSlot *slot = tree_slot(ui, item);
            HTREEITEM selected = tree_row_item(ui, ui->tree_hidden_id);
            if (item && selected && (item == ui->tree_collapsing ||
                (!(TreeView_GetItemState(ui->tree, item, TVIS_EXPANDED) & TVIS_EXPANDED) &&
                 tree_descends_from(ui, selected, item)))) break;
            if (slot && !slot->row) {
                // A synthetic caret controls disclosure. The last result stays
                // selected in the model for another view, with no file actions here.
                remember_hidden_tree_selection(ui, slot);
            } else {
                ui->tree_hidden_id = 0;
                select_row(ui, slot ? slot->row : 0);
            }
        }
        break;
    case TVN_ITEMEXPANDINGW: {
        const NMTREEVIEWW *expanding = (const NMTREEVIEWW *)note;
        if (expanding->action & TVE_COLLAPSE) prepare_tree_collapse(ui, expanding->itemNew.hItem);
        break;
    }
    case TVN_ITEMEXPANDEDW:
        tree_disclosure_changed(ui, ((const NMTREEVIEWW *)note)->itemNew.hItem);
        break;
    case TVN_GETDISPINFOW: {
        TVITEMW *item = &((NMTVDISPINFOW *)note)->item;
        uint64_t row = item->lParam > 0 && (size_t)item->lParam <= ui->tree_capacity ?
                       ui->tree_slots[item->lParam].row : 0;
        int icon = row ? drill_win_icon(ui->actions, row, false, ui->painting_results == ui->tree) :
                         drill_win_folder_icon(ui->actions);
        item->iImage = item->iSelectedImage = icon;
        break;
    }
    case NM_CUSTOMDRAW: {
        NMTVCUSTOMDRAW *draw = (NMTVCUSTOMDRAW *)note;
        if (draw->nmcd.dwDrawStage == CDDS_PREPAINT) return CDRF_NOTIFYITEMDRAW;
        if (draw->nmcd.dwDrawStage == CDDS_ITEMPREPAINT) {
            if (!(draw->nmcd.uItemState & CDIS_SELECTED)) {
                draw->clrText = ui->text_color;
                draw->clrTextBk = ui->list_color;
            }
            return ui->highlight && drill_win_highlight(ui->actions) ? CDRF_NOTIFYPOSTPAINT : CDRF_DODEFAULT;
        }
        if (draw->nmcd.dwDrawStage == CDDS_ITEMPOSTPAINT) {
            RECT label;
            LPARAM key = draw->nmcd.lItemlParam;
            HTREEITEM item = (HTREEITEM)draw->nmcd.dwItemSpec;
            if (key > 0 && (size_t)key <= ui->tree_capacity &&
                TreeView_GetItemRect(ui->tree, item, &label, TRUE)) {
                draw_result_name(ui, &draw->nmcd, ui->tree_slots[key].row,
                                 label, false, true, ui->list_color);
            }
        }
        break;
    }
    case NM_DBLCLK: {
        POINT pos;
        GetCursorPos(&pos);
        ScreenToClient(ui->tree, &pos);
        DrillTreeSlot *slot = tree_hit(ui, pos);
        if (slot && slot->row && slot->row == ui->press_id) {
            drill_win_open(ui->actions, slot->row);
            return TRUE;
        }
        break;
    }
    }
    return 0;
}
