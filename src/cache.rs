use std::collections::HashMap;
use std::sync::Mutex;

use bytes::Bytes;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ResizeVariant {
    Thumb = 0,
    Big = 1,
    Full = 2,
}

/// Packs `(location_id, variant, image_index)` into a compact 64-bit integer cache key
/// mapping `"image-index" => binary_blob` in memory.
#[inline]
pub fn make_cache_key(location_id: u16, variant: ResizeVariant, image_index: usize) -> u64 {
    let idx = (image_index as u64) & ((1_u64 << 44) - 1);
    let var_bits = ((variant as u64) & 0x0f) << 44;
    let loc_bits = (location_id as u64) << 48;
    loc_bits | var_bits | idx
}

#[derive(Debug, Clone, Copy)]
pub struct CacheStats {
    pub used_bytes: usize,
    pub max_bytes: usize,
    pub entries: usize,
    pub hits: u64,
    pub misses: u64,
    pub evictions: u64,
}

struct Node {
    key: u64,
    blob: Bytes,
    prev: Option<usize>,
    next: Option<usize>,
}

struct LruInner {
    max_bytes: usize,
    used_bytes: usize,
    nodes: Vec<Option<Node>>,
    free_slots: Vec<usize>,
    index: HashMap<u64, usize>,
    head: Option<usize>,
    tail: Option<usize>,
    hits: u64,
    misses: u64,
    evictions: u64,
}

impl LruInner {
    fn new(max_bytes: usize) -> Self {
        Self {
            max_bytes,
            used_bytes: 0,
            nodes: Vec::new(),
            free_slots: Vec::new(),
            index: HashMap::new(),
            head: None,
            tail: None,
            hits: 0,
            misses: 0,
            evictions: 0,
        }
    }

    fn detach(&mut self, slot: usize) {
        let (prev, next) = {
            let node = self.nodes[slot].as_mut().expect("valid LRU slot");
            let p = node.prev.take();
            let n = node.next.take();
            (p, n)
        };

        if let Some(p) = prev {
            self.nodes[p].as_mut().expect("valid prev slot").next = next;
        } else {
            self.head = next;
        }

        if let Some(n) = next {
            self.nodes[n].as_mut().expect("valid next slot").prev = prev;
        } else {
            self.tail = prev;
        }
    }

    fn attach_front(&mut self, slot: usize) {
        {
            let node = self.nodes[slot].as_mut().expect("valid LRU slot");
            node.prev = None;
            node.next = self.head;
        }

        if let Some(old_head) = self.head {
            self.nodes[old_head].as_mut().expect("valid head slot").prev = Some(slot);
        } else {
            self.tail = Some(slot);
        }

        self.head = Some(slot);
    }

    fn remove_slot(&mut self, slot: usize) -> Node {
        self.detach(slot);
        let node = self.nodes[slot].take().expect("valid LRU slot");
        self.index.remove(&node.key);
        self.used_bytes = self.used_bytes.saturating_sub(node.blob.len());
        self.free_slots.push(slot);
        node
    }

    fn get(&mut self, key: u64, count_stats: bool) -> Option<Bytes> {
        let Some(&slot) = self.index.get(&key) else {
            if count_stats {
                self.misses += 1;
            }
            return None;
        };

        if self.head != Some(slot) {
            self.detach(slot);
            self.attach_front(slot);
        }

        if count_stats {
            self.hits += 1;
        }
        Some(self.nodes[slot].as_ref().expect("valid LRU slot").blob.clone())
    }

    fn insert(&mut self, key: u64, blob: Bytes) {
        let blob_len = blob.len();
        if self.max_bytes == 0 || blob_len == 0 || blob_len > self.max_bytes {
            return;
        }

        if let Some(&existing_slot) = self.index.get(&key) {
            self.remove_slot(existing_slot);
        }

        while self.used_bytes + blob_len > self.max_bytes {
            let Some(lru_slot) = self.tail else {
                break;
            };
            self.remove_slot(lru_slot);
            self.evictions += 1;
        }

        let slot = self.free_slots.pop().unwrap_or_else(|| {
            let s = self.nodes.len();
            self.nodes.push(None);
            s
        });

        self.used_bytes += blob_len;
        self.nodes[slot] = Some(Node {
            key,
            blob,
            prev: None,
            next: None,
        });
        self.index.insert(key, slot);
        self.attach_front(slot);
    }

    fn stats(&self) -> CacheStats {
        CacheStats {
            used_bytes: self.used_bytes,
            max_bytes: self.max_bytes,
            entries: self.index.len(),
            hits: self.hits,
            misses: self.misses,
            evictions: self.evictions,
        }
    }
}

/// Thread-safe byte-bounded in-memory LRU cache (`image_key => binary_blob`).
pub struct ByteLruCache {
    inner: Mutex<LruInner>,
}

impl ByteLruCache {
    pub fn new(max_bytes: usize) -> Self {
        Self {
            inner: Mutex::new(LruInner::new(max_bytes)),
        }
    }

    pub fn get(&self, key: u64) -> Option<Bytes> {
        let mut guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        guard.get(key, true)
    }

    pub fn get_quiet(&self, key: u64) -> Option<Bytes> {
        let mut guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        guard.get(key, false)
    }

    pub fn insert(&self, key: u64, blob: Bytes) {
        let mut guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        guard.insert(key, blob);
    }

    pub fn stats(&self) -> CacheStats {
        let guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        guard.stats()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_lru_forward_washout_and_backward_hits() {
        // Capacity = 300 bytes; each image blob = 100 bytes => holds 3 images
        let cache = ByteLruCache::new(300);

        for i in 0..5_usize {
            let k = make_cache_key(0, ResizeVariant::Big, i);
            cache.insert(k, Bytes::from(vec![i as u8; 100]));
        }

        // After paging forward 0..5, keys 0 and 1 were washed out; 2, 3, 4 remain
        assert!(cache.get(make_cache_key(0, ResizeVariant::Big, 0)).is_none());
        assert!(cache.get(make_cache_key(0, ResizeVariant::Big, 1)).is_none());

        // Navigating backward hits 4, 3, 2 in RAM!
        assert_eq!(
            cache.get(make_cache_key(0, ResizeVariant::Big, 4)).unwrap()[0],
            4
        );
        assert_eq!(
            cache.get(make_cache_key(0, ResizeVariant::Big, 3)).unwrap()[0],
            3
        );
        assert_eq!(
            cache.get(make_cache_key(0, ResizeVariant::Big, 2)).unwrap()[0],
            2
        );

        // Now 2 is MRU, 3 is middle, 4 is LRU. Inserting key 1 evicts key 4!
        cache.insert(
            make_cache_key(0, ResizeVariant::Big, 1),
            Bytes::from(vec![1_u8; 100]),
        );
        assert!(cache.get(make_cache_key(0, ResizeVariant::Big, 4)).is_none());
        assert!(cache.get(make_cache_key(0, ResizeVariant::Big, 2)).is_some());
        assert!(cache.get(make_cache_key(0, ResizeVariant::Big, 3)).is_some());
        assert!(cache.get(make_cache_key(0, ResizeVariant::Big, 1)).is_some());

        let stats = cache.stats();
        assert_eq!(stats.used_bytes, 300);
        assert_eq!(stats.entries, 3);
    }

    #[test]
    fn test_thumb_big_and_full_do_not_collide() {
        let cache = ByteLruCache::new(1024);
        let kt = make_cache_key(0, ResizeVariant::Thumb, 42);
        let kb = make_cache_key(0, ResizeVariant::Big, 42);
        let kf = make_cache_key(0, ResizeVariant::Full, 42);

        cache.insert(kt, Bytes::from_static(b"thumb42"));
        cache.insert(kb, Bytes::from_static(b"big42_payload"));
        cache.insert(kf, Bytes::from_static(b"full42_webp_payload"));

        assert_eq!(cache.get(kt).unwrap().as_ref(), b"thumb42");
        assert_eq!(cache.get(kb).unwrap().as_ref(), b"big42_payload");
        assert_eq!(cache.get(kf).unwrap().as_ref(), b"full42_webp_payload");
    }
}
