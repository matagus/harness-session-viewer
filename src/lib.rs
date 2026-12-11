//! Reading Pi Coding Agent sessions: where they live, what is in them, and
//! how to search them. No UI here; the binary owns the widgets.

/// Distinct values, sorted — the shape filter dropdowns want.
/// Public because the binary crate shares it for its own dropdowns.
pub fn distinct_sorted<T: Ord>(values: impl IntoIterator<Item = T>) -> Vec<T> {
    values
        .into_iter()
        .collect::<std::collections::BTreeSet<_>>()
        .into_iter()
        .collect()
}

pub mod file_paths;
pub mod markdown_view;
pub mod paths;
pub mod sessions;
#[cfg(test)]
pub mod test_util;
