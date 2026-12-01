//! The alert sound, through Windows PowerShell (WSL).
//!
//! It plays one of Windows' built-in system sounds, which every Windows machine has.
//! The visual alert (toast and flashing row) is drawn by the dashboard itself, so
//! nothing here shows a Windows notification. Failures are ignored: a sound that
//! cannot play must not disturb the dashboard.

use std::process::{Command, Stdio};
use std::thread;

// The sound plays on another thread, so the process must outlive it.
const SOUND: &str =
    "[System.Media.SystemSounds]::Exclamation.Play(); Start-Sleep -Milliseconds 1200";

/// Plays the alert sound without blocking the caller.
pub fn chime() {
    thread::spawn(|| {
        let _ = Command::new("powershell.exe")
            .args(["-NoProfile", "-NonInteractive", "-Command", SOUND])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
    });
}

#[cfg(test)]
mod tests {
    /// Plays the real sound: `cargo test -- --ignored`.
    #[test]
    #[ignore = "plays a sound"]
    fn plays_a_real_sound() {
        super::chime();
        std::thread::sleep(std::time::Duration::from_secs(3));
    }
}
