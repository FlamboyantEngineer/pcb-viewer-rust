//! Groups of things that are joined two by two: each has the place of another one of its group, or its own
//! when it stands for the group.

/// The one that stands for the group of `i`.
pub(crate) fn root(group: &mut [usize], mut i: usize) -> usize {
    while group[i] != i {
        group[i] = group[group[i]];
        i = group[i];
    }
    i
}

/// Makes one group of two.
pub(crate) fn join(group: &mut [usize], a: usize, b: usize) {
    let (a, b) = (root(group, a), root(group, b));
    // The earlier face stands for the group, whatever the order of joining.
    group[a.max(b)] = a.min(b);
}
