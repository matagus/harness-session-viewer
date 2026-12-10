//! Where the Pi Coding Agent keeps its sessions.

use std::path::PathBuf;

/// Root of the session store (`~/.pi/agent/sessions`), honouring
/// `PI_CODING_AGENT_DIR` the way the agent itself does.
pub fn sessions_dir() -> Option<PathBuf> {
    if let Some(dir) = std::env::var_os("PI_CODING_AGENT_DIR") {
        return Some(PathBuf::from(dir).join("sessions"));
    }
    std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".pi/agent/sessions"))
}
