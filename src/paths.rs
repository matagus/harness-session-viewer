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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_util::{EnvVar, env_guard};

    #[test]
    fn agent_dir_override_wins_over_home() {
        let _lock = env_guard();
        let _home = EnvVar::set("HOME", "/home/me");
        let _agent = EnvVar::set("PI_CODING_AGENT_DIR", "/custom/agent");
        assert_eq!(
            sessions_dir(),
            Some(PathBuf::from("/custom/agent/sessions"))
        );
    }

    #[test]
    fn home_is_the_default_and_nothing_means_no_store() {
        let _lock = env_guard();
        let _agent = EnvVar::unset("PI_CODING_AGENT_DIR");
        let _home = EnvVar::set("HOME", "/home/me");
        assert_eq!(
            sessions_dir(),
            Some(PathBuf::from("/home/me/.pi/agent/sessions"))
        );
        let _home = EnvVar::unset("HOME");
        assert_eq!(sessions_dir(), None);
    }
}
