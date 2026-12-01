use crate::rows::{text, Rows};
use std::collections::HashMap;
use std::ffi::{c_char, CString};
use std::path::{Component, Path, PathBuf};

#[repr(C)]
pub(super) struct DrillTreeNode {
    pub id: u64,
    pub parent_id: u64,
    pub row_id: u64,
    pub row_index: usize,
    pub name: *const c_char,
}

struct Node {
    parent: Option<usize>,
    name: CString,
    row_id: u64,
    ordered: bool,
}

#[derive(Clone, Copy, Default)]
struct Links {
    seen: bool,
    first_child: Option<usize>,
    last_child: Option<usize>,
    next_sibling: Option<usize>,
}

#[derive(Default)]
pub(super) struct Tree {
    revision: u64,
    order_revision: u64,
    first_row_id: u64,
    id_offset: u64,
    nodes: Vec<Node>,
    paths: HashMap<PathBuf, usize>,
    row_nodes: Vec<usize>,
    order: Vec<usize>,
}

impl Tree {
    pub fn revision(&self) -> u64 {
        self.revision
    }

    pub fn reset(&mut self) {
        *self = Self {
            id_offset: self.id_offset + self.nodes.len() as u64,
            ..Self::default()
        };
    }

    pub fn sync(&mut self, rows: &Rows) -> usize {
        if self.revision == rows.revision() {
            return self.order.len();
        }
        if self.first_row_id != rows.first_id() {
            self.reset();
            self.first_row_id = rows.first_id();
        }
        let first = self.row_nodes.len();
        for (slot, row) in rows.entries().iter().enumerate().skip(first) {
            let entry = &row.hit.entry;
            let mut index = self.path_node(&entry.path);
            if self.nodes[index].row_id != 0 {
                // Multiple hits can share a path and still have different actions.
                index = self.push_node(self.nodes[index].parent, &entry.path);
            }
            self.nodes[index].name = text(entry.name.clone());
            self.nodes[index].row_id = self.first_row_id + slot as u64;
            self.row_nodes.push(index);
        }
        if self.order_revision != rows.order_revision() {
            self.order_nodes(rows);
            self.order_revision = rows.order_revision();
        } else {
            self.append_order(&rows.displayed_slots()[first..]);
        }
        self.revision = rows.revision();
        self.order.len()
    }

    // Work on original path components and their ancestors without filesystem
    // access. Aliases and names with invalid Unicode retain their own paths.
    fn path_node(&mut self, path: &Path) -> usize {
        let mut missing = Vec::new();
        let mut next = Some(path);
        let mut parent = loop {
            let Some(path) = next else { break None };
            if let Some(&known) = self.paths.get(path) {
                break Some(known);
            }
            missing.push(path);
            next = path.parent().filter(|p| !p.as_os_str().is_empty());
        };
        for path in missing.into_iter().rev() {
            let index = self.push_node(parent, path);
            self.paths.insert(path.to_owned(), index);
            parent = Some(index);
        }
        parent.expect("the result path always has a node")
    }

    fn push_node(&mut self, parent: Option<usize>, path: &Path) -> usize {
        let name = match path.components().next_back() {
            Some(Component::Normal(name)) => name,
            Some(component @ (Component::CurDir | Component::ParentDir)) => component.as_os_str(),
            _ => path.as_os_str(), // Keep a drive or UNC share together with its root.
        };
        let index = self.nodes.len();
        self.nodes.push(Node {
            parent,
            name: text(name.to_string_lossy().into_owned()),
            row_id: 0,
            ordered: false,
        });
        index
    }

    fn append_order(&mut self, slots: &[usize]) {
        for &slot in slots {
            let start = self.order.len();
            let mut next = Some(self.row_nodes[slot]);
            while let Some(index) = next {
                let node = &mut self.nodes[index];
                if node.ordered {
                    break;
                }
                node.ordered = true;
                self.order.push(index);
                next = node.parent;
            }
            // Only unseen ancestors belong in the suffix, with parents first.
            self.order[start..].reverse();
        }
    }

    fn order_nodes(&mut self, rows: &Rows) {
        // The extra link collects the forest roots. Visit the displayed rows
        // in order and link each node on its first encounter, so a group is
        // positioned by its earliest hit, including an actionable group row.
        let root = self.nodes.len();
        let mut links = vec![Links::default(); root + 1];
        links[root].seen = true;
        for &slot in rows.displayed_slots() {
            let mut index = self.row_nodes[slot];
            while !links[index].seen {
                links[index].seen = true;
                self.nodes[index].ordered = true;
                let parent = self.nodes[index].parent.unwrap_or(root);
                if let Some(previous) = links[parent].last_child.replace(index) {
                    links[previous].next_sibling = Some(index);
                } else {
                    links[parent].first_child = Some(index);
                }
                index = parent;
            }
        }

        self.order.clear();
        let mut siblings = Vec::new();
        let mut next = links[root].first_child;
        while let Some(index) = next {
            self.order.push(index);
            let link = links[index];
            if let Some(child) = link.first_child {
                siblings.extend(link.next_sibling);
                next = Some(child);
            } else {
                next = link.next_sibling.or_else(|| siblings.pop());
            }
        }
    }

    pub fn node(&self, rows: &Rows, index: usize) -> Option<DrillTreeNode> {
        let &slot = self.order.get(index)?;
        Some(self.native_node(rows, slot))
    }

    pub fn row_node(&self, rows: &Rows, insertion_index: usize) -> Option<DrillTreeNode> {
        let &slot = self.row_nodes.get(insertion_index)?;
        Some(self.native_node(rows, slot))
    }

    fn native_node(&self, rows: &Rows, slot: usize) -> DrillTreeNode {
        let node = &self.nodes[slot];
        let id = |slot: usize| self.id_offset + slot as u64 + 1;
        DrillTreeNode {
            id: id(slot),
            parent_id: node.parent.map_or(0, id),
            row_id: node.row_id,
            row_index: rows.index_of(node.row_id).unwrap_or(usize::MAX),
            name: node.name.as_ptr(),
        }
    }
}

#[cfg(test)]
mod tests;
