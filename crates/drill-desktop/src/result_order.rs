use std::ops::Range;

/// New ranked hits occupy this range immediately before lower-ranked hits at `boundary`.
/// The caller splices at its start and advances the tier boundary to its end.
pub(super) fn exact_batch(
    boundary: usize,
    selected: Option<usize>,
    count: usize,
) -> (Range<usize>, Option<usize>) {
    let selected = selected.map(|i| if i >= boundary { i + count } else { i });
    (boundary..boundary + count, selected)
}
