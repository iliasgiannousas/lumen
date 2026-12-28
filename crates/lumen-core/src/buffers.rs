use std::collections::HashMap;
use std::io;
use std::path::{Path, PathBuf};

use crate::{Document, normalize_path};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct BufferId(pub u64);

impl BufferId {
    pub const fn raw(self) -> u64 {
        self.0
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TabInfo {
    pub index: usize,
    pub tab_id: u64,
    pub file_name: String,
    pub is_dirty: bool,
    pub is_active: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TabMeta {
    pub info: TabInfo,
    pub path: Option<PathBuf>,
    pub is_pinned: bool,
    pub is_preview: bool,
}

#[derive(Debug)]
pub struct BufferManager {
    buffers: HashMap<BufferId, Document>,
    order: Vec<BufferId>,
    next_id: u64,
}

impl Default for BufferManager {
    fn default() -> Self {
        Self::new()
    }
}

impl BufferManager {
    pub fn new() -> Self {
        Self::from_document(Document::new())
    }

    pub fn from_document(doc: Document) -> Self {
        let initial_id = BufferId(1);
        let mut buffers = HashMap::new();
        buffers.insert(initial_id, doc);
        Self {
            buffers,
            order: vec![initial_id],
            next_id: 2,
        }
    }

    fn alloc_id(&mut self) -> BufferId {
        let id = BufferId(self.next_id);
        self.next_id += 1;
        id
    }

    pub fn get(&self, id: BufferId) -> Option<&Document> {
        self.buffers.get(&id)
    }

    pub fn get_mut(&mut self, id: BufferId) -> Option<&mut Document> {
        self.buffers.get_mut(&id)
    }

    pub fn open_or_focus<P: AsRef<Path>>(&mut self, path: P) -> io::Result<BufferId> {
        self.open_or_focus_with_status(path).map(|(id, _)| id)
    }

    pub fn open_or_focus_with_status<P: AsRef<Path>>(
        &mut self,
        path: P,
    ) -> io::Result<(BufferId, bool)> {
        if let Some(existing_id) = self.find_by_path(path.as_ref()) {
            return Ok((existing_id, true));
        }

        let doc = Document::open_file(path.as_ref())?;
        let id = self.alloc_id();
        self.buffers.insert(id, doc);
        self.order.push(id);
        Ok((id, false))
    }

    pub fn new_untitled(&mut self) -> BufferId {
        let id = self.alloc_id();
        self.buffers.insert(id, Document::new());
        self.order.push(id);
        id
    }

    pub fn new_document(&mut self, doc: Document) -> BufferId {
        let id = self.alloc_id();
        self.buffers.insert(id, doc);
        self.order.push(id);
        id
    }

    pub fn close_buffer(&mut self, id: BufferId) -> Option<Document> {
        let doc = self.buffers.remove(&id)?;
        if let Some(pos) = self.order.iter().position(|&existing| existing == id) {
            self.order.remove(pos);
        }
        Some(doc)
    }

    pub fn find_by_path(&self, path: &Path) -> Option<BufferId> {
        let target = normalize_path(path);
        self.order.iter().copied().find(|id| {
            self.buffers
                .get(id)
                .and_then(|doc| doc.path())
                .is_some_and(|p| normalize_path(p) == target)
        })
    }

    pub fn contains(&self, id: BufferId) -> bool {
        self.buffers.contains_key(&id)
    }

    pub fn len(&self) -> usize {
        self.buffers.len()
    }

    pub fn is_empty(&self) -> bool {
        self.buffers.is_empty()
    }

    pub fn buffer_ids(&self) -> &[BufferId] {
        &self.order
    }

    pub fn iter(&self) -> impl Iterator<Item = (BufferId, &Document)> {
        self.order
            .iter()
            .filter_map(|&id| self.buffers.get(&id).map(|doc| (id, doc)))
    }

    pub fn tab_infos_for(&self, tabs: &[BufferId], active_tab: usize) -> Vec<TabInfo> {
        tabs.iter()
            .enumerate()
            .filter_map(|(index, &id)| {
                let doc = self.buffers.get(&id)?;
                Some(TabInfo {
                    index,
                    tab_id: id.0,
                    file_name: doc.file_name().to_string(),
                    is_dirty: doc.is_dirty(),
                    is_active: index == active_tab,
                })
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn initial_state_and_untitled_buffers() {
        let mut bm = BufferManager::new();
        assert_eq!(bm.len(), 1);
        assert!(!bm.is_empty());
        assert_eq!(bm.buffer_ids(), &[BufferId(1)]);
        assert_eq!(BufferId(1).raw(), 1);
        assert!(bm.contains(BufferId(1)));
        assert_eq!(bm.get(BufferId(1)).unwrap().file_name(), "untitled");

        let id2 = bm.new_untitled();
        assert_eq!(id2, BufferId(2));
        assert_eq!(bm.len(), 2);
        assert_eq!(bm.buffer_ids(), &[BufferId(1), BufferId(2)]);

        let id3 = bm.new_untitled();
        assert_eq!(id3, BufferId(3));
        assert_eq!(bm.buffer_ids(), &[BufferId(1), BufferId(2), BufferId(3)]);

        let closed = bm.close_buffer(id2).expect("close buffer 2");
        assert_eq!(closed.file_name(), "untitled");
        assert!(!bm.contains(id2));
        assert_eq!(bm.len(), 2);
        assert_eq!(bm.buffer_ids(), &[BufferId(1), BufferId(3)]);
        assert!(bm.close_buffer(id2).is_none());

        // Monotonic IDs never reuse closed IDs.
        let id4 = bm.new_untitled();
        assert_eq!(id4, BufferId(4));
    }

    #[test]
    fn tab_infos_for_reflects_pane_tabs_and_dirty_flags() {
        let mut bm = BufferManager::from_document(Document::from_text("first"));
        let id1 = bm.buffer_ids()[0];
        let id2 = bm.new_untitled();
        bm.get_mut(id2).unwrap().insert_str("edited");

        let infos = bm.tab_infos_for(&[id2, id1], 1);
        assert_eq!(infos.len(), 2);
        assert_eq!(infos[0].index, 0);
        assert_eq!(infos[0].tab_id, id2.raw());
        assert!(infos[0].is_dirty);
        assert!(!infos[0].is_active);
        assert_eq!(infos[1].index, 1);
        assert_eq!(infos[1].tab_id, id1.raw());
        assert!(!infos[1].is_dirty);
        assert!(infos[1].is_active);
    }
}
