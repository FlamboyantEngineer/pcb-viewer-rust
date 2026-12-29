//! Groups of numbered things that are joined two by two.

/// Groups of the things `0..count`, each in a group of its own at first. The lowest number of a group stands for it,
/// whatever the order of joining. All methods but [`Sets::new`] and [`Sets::add`] panic for a number that was not given out.
///
/// ```
/// let mut sets = ecad_model::sets::Sets::new(4);
/// assert!(sets.join(3, 1));
/// assert!(!sets.join(1, 3));
/// assert_eq!([0, 1, 2, 3].map(|i| sets.find(i)), [0, 1, 2, 1]);
/// ```
#[derive(Debug, Clone, Default)]
pub struct Sets(Vec<usize>);

impl Sets {
    /// `count` groups of one.
    pub fn new(count: usize) -> Self {
        Self((0..count).collect())
    }

    /// Adds a group of one and returns its number, the next free one.
    pub fn add(&mut self) -> usize {
        self.0.push(self.0.len());
        self.0.len() - 1
    }

    /// The number that stands for the group of `n`.
    pub fn find(&mut self, mut n: usize) -> usize {
        while self.0[n] != n {
            // Halves the way for the next search.
            self.0[n] = self.0[self.0[n]];
            n = self.0[n];
        }
        n
    }

    /// Puts `a` and `b` in one group. `false` when they were in one already.
    pub fn join(&mut self, a: usize, b: usize) -> bool {
        let (a, b) = (self.find(a), self.find(b));
        self.0[a.max(b)] = a.min(b);
        a != b
    }

    /// Makes groups of one again of whole groups, so that a large list can be used for many small searches. `members`
    /// are all members of these groups.
    pub(crate) fn part(&mut self, members: impl IntoIterator<Item = usize>) {
        for n in members {
            self.0[n] = n;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_lowest_number_stands_for_a_group_that_grows() {
        let mut sets = Sets::default();
        assert_eq!([sets.add(), sets.add(), sets.add()], [0, 1, 2]);
        assert!(sets.join(2, 1));
        assert_eq!(sets.add(), 3);
        assert!(sets.join(2, 3));
        assert!(!sets.join(3, 1));
        assert_eq!([0, 1, 2, 3].map(|n| sets.find(n)), [0, 1, 1, 1]);
        assert!(sets.join(3, 0));
        assert_eq!([0, 1, 2, 3].map(|n| sets.find(n)), [0; 4]);
    }
}
