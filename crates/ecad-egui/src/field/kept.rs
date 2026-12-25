//! What stays on the GPU between frames, so that a frame that comes round again uploads nothing.

use std::collections::{HashMap, HashSet};
use std::hash::Hash;
use std::sync::Weak;

/// Most bytes of one kind that are kept without being drawn.
pub(crate) const ROOM: usize = 128 << 20;

/// Whether what an upload was made of may still be asked for.
pub(crate) trait Source {
    fn is_held(&self) -> bool;
}

impl<T: ?Sized> Source for Weak<T> {
    fn is_held(&self) -> bool {
        self.strong_count() > 0
    }
}

struct Item<V, S> {
    value: V,
    /// Bytes on the GPU.
    size: usize,
    source: S,
    /// The last [`Kept::turn`] that drew it.
    used: u64,
}

/// Uploads by what they were made of. The host decides what is kept: an upload goes with the last
/// owner of its numbers, or when there is no room.
pub(crate) struct Kept<K, V, S> {
    items: HashMap<K, Item<V, S>>,
    turn: u64,
}

impl<K, V, S> Default for Kept<K, V, S> {
    fn default() -> Self {
        Self {
            items: HashMap::new(),
            turn: 0,
        }
    }
}

impl<K: Copy + Eq + Hash, V, S: Source> Kept<K, V, S> {
    /// Begins a frame that draws `wanted` and hands out what is to be freed: what nobody holds the
    /// numbers of, and beyond `room` what was not drawn for the longest time. What is wanted stays.
    pub fn turn(&mut self, wanted: &HashSet<K>, room: usize) -> Vec<V> {
        self.turn += 1;
        for key in wanted {
            if let Some(item) = self.items.get_mut(key) {
                item.used = self.turn;
            }
        }
        let now = self.turn;
        let gone = |_: &K, i: &mut Item<V, S>| i.used < now && !i.source.is_held();
        let mut out: Vec<V> = self.items.extract_if(gone).map(|(_, i)| i.value).collect();
        let idle = self.items.iter().filter(|(_, i)| i.used < now);
        let mut idle: Vec<_> = idle.map(|(k, i)| (i.used, i.size, *k)).collect();
        idle.sort_unstable_by_key(|(used, ..)| *used);
        let mut bytes: usize = idle.iter().map(|(_, size, _)| size).sum();
        for (_, size, key) in idle {
            if bytes <= room {
                break;
            }
            bytes -= size;
            out.extend(self.items.remove(&key).map(|i| i.value));
        }
        out
    }

    pub fn get(&self, key: &K) -> Option<&V> {
        self.items.get(key).map(|i| &i.value)
    }

    /// Adds an upload for the frame begun last.
    pub fn insert(&mut self, key: K, value: V, size: usize, source: S) {
        let used = self.turn;
        let item = Item {
            value,
            size,
            source,
            used,
        };
        self.items.insert(key, item);
    }

    /// Bytes of all.
    pub fn size(&self) -> usize {
        self.items.values().map(|i| i.size).sum()
    }

    pub fn drain(&mut self) -> impl Iterator<Item = V> {
        self.items.drain().map(|(_, i)| i.value)
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;

    #[test]
    fn uploads_stay_while_their_numbers_do_and_the_oldest_make_room() {
        let numbers: [Arc<()>; 5] = std::array::from_fn(|_| Arc::new(()));
        let mut kept: Kept<u8, u8, Weak<()>> = Kept::default();
        for (key, source) in (0_u8..).zip(&numbers) {
            assert_eq!(kept.turn(&[key].into(), 200), Vec::<u8>::new());
            kept.insert(key, key, 30, Arc::downgrade(source));
        }
        assert_eq!(kept.size(), 150);
        // Frame 0 comes round again. Of the other four the oldest is one too many.
        assert_eq!(kept.turn(&[0].into(), 100), [1]);
        assert_eq!(kept.get(&0), Some(&0));
        let [first, _, second, later @ ..] = numbers;
        drop(second);
        assert_eq!(kept.turn(&[4].into(), 100), [2]);
        assert_eq!([1, 2].map(|key| kept.get(&key)), [None; 2]);
        // What is drawn stays, however large it is. Without a source it does too, until then.
        assert_eq!(kept.turn(&[0, 3, 4].into(), 0), Vec::<u8>::new());
        drop((first, later));
        let mut left = kept.turn(&HashSet::new(), 100);
        left.sort_unstable();
        assert_eq!(left, [0, 3, 4], "dropped with the numbers");
        assert_eq!(kept.size(), 0);
    }
}
