//! Reading Pi Coding Agent sessions: where they live, what is in them, and
//! how to search them. No UI here; the binary owns the widgets.

pub mod file_paths;
pub mod markdown_view;
pub mod paths;
pub mod sessions;
#[cfg(test)]
pub mod test_util;
