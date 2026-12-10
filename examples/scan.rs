//! Times a full scan: `cargo run --example scan`.
fn main() {
    let dir = harness_session_viewer::paths::sessions_dir().unwrap();
    let t = std::time::Instant::now();
    let sessions = harness_session_viewer::sessions::scan(&dir);
    println!("{} sessions in {:?}", sessions.len(), t.elapsed());
    if let Some(s) = sessions.iter().max_by_key(|s| s.replies().len()) {
        println!("busiest: {} ({} replies)", s.title, s.replies().len());
    }
}
