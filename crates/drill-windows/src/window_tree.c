/* The native control owns disclosure, keyboard navigation, and accessibility.
 * Slots track stable model nodes independently of their current display order. */
struct DrillTreeSlot {
    HTREEITEM item, last_child;
    size_t rank, last_existing_rank;
    uint64_t row;
    bool sort_children;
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
    DrillTreeSlot *slot = tree_slot(ui, TreeView_GetSelection(ui->tree));
    size_t index = slot && slot->row ? drill_row_index(ui->model, slot->row) : SIZE_MAX;
    return index <= INT_MAX ? (int)index : -1;
}

static HTREEITEM tree_row_item(const DrillWindow *ui, uint64_t row) {
    if (!row || row < ui->tree_first_row || row - ui->tree_first_row >= ui->tree_row_count) return NULL;
    return ui->tree_rows[row - ui->tree_first_row];
}

static bool tree_item_displayable(const DrillWindow *ui, HTREEITEM item) {
    for (HTREEITEM parent = TreeView_GetParent(ui->tree, item); parent;
         parent = TreeView_GetParent(ui->tree, parent)) {
        if (!(TreeView_GetItemState(ui->tree, parent, TVIS_EXPANDED) & TVIS_EXPANDED)) return false;
    }
    return true;
}

static void remember_hidden_tree_selection(DrillWindow *ui, DrillTreeSlot *caret) {
    HTREEITEM selected = tree_row_item(ui, ui->selected_id);
    ui->tree_hidden_id = caret && !caret->row && selected && !tree_item_displayable(ui, selected) ?
                         ui->selected_id : 0;
}

static void show_tree_row(DrillWindow *ui, uint64_t row) {
    ui->tree_hidden_id = 0;
    HTREEITEM item = tree_row_item(ui, row);
    TreeView_SelectItem(ui->tree, item);
    if (item) TreeView_EnsureVisible(ui->tree, item);
}

static void tree_disclosure_changed(DrillWindow *ui) {
    if (ui->syncing || ui->view != MENU_TREE) return;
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

static void choose_visible_tree_row(DrillWindow *ui, bool down) {
    HTREEITEM item = TreeView_GetSelection(ui->tree);
    DrillTreeSlot *start = tree_slot(ui, item);
    bool started_at_result = start && start->row;
    UINT direction = down ? TVGN_NEXTVISIBLE : TVGN_PREVIOUSVISIBLE;
    if (item) item = TreeView_GetNextItem(ui->tree, item, direction);
    else if (down) item = TreeView_GetRoot(ui->tree);
    for (; item; item = TreeView_GetNextItem(ui->tree, item, direction)) {
        DrillTreeSlot *slot = tree_slot(ui, item);
        if (!slot || !slot->row) continue;
        ui->tree_hidden_id = 0;
        select_row(ui, slot->row);
        ui->syncing = true;
        TreeView_SelectItem(ui->tree, item);
        TreeView_EnsureVisible(ui->tree, item);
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
    ui->tree_node_count = 0;
    ui->tree_row_capacity = 0;
    ui->tree_row_count = 0;
    ui->tree_base = 0;
    ui->tree_first_row = 0;
    ui->tree_hidden_id = 0;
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

static void expand_initial_tree(DrillWindow *ui) {
    for (HTREEITEM root = TreeView_GetRoot(ui->tree); root; root = TreeView_GetNextSibling(ui->tree, root)) {
        // Open the initial path leading to the first group so the user can see
        // results even when the search root is several directories deep.
        HTREEITEM item = root;
        while (item) {
            HTREEITEM child = TreeView_GetChild(ui->tree, item);
            if (!child) break;
            TreeView_Expand(ui->tree, item, TVE_EXPAND);
            DrillTreeSlot *slot = tree_slot(ui, child);
            item = slot && !slot->row && !TreeView_GetNextSibling(ui->tree, child) ? child : NULL;
        }
    }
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
        if (initial) expand_initial_tree(ui);
    } else {
        reset_tree(ui);
    }
    SendMessageW(ui->tree, WM_SETREDRAW, TRUE, 0);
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
    case TVN_ITEMEXPANDEDW:
        tree_disclosure_changed(ui);
        break;
    case TVN_GETDISPINFOW: {
        TVITEMW *item = &((NMTVDISPINFOW *)note)->item;
        uint64_t row = item->lParam > 0 && (size_t)item->lParam <= ui->tree_capacity ?
                       ui->tree_slots[item->lParam].row : 0;
        int icon = row ? drill_win_icon(ui->actions, row, false) : drill_win_folder_icon(ui->actions);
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
