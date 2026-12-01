//! Desktop toast and sound, through Windows PowerShell (WSL).
//!
//! Text reaches the script as environment variables, never pasted into it, so a
//! session name cannot inject commands. Failures are ignored: an alert that cannot
//! be shown must not disturb the dashboard.

use std::env;
use std::process::{Command, Stdio};
use std::thread;

const TOAST: &str = r#"
[Windows.UI.Notifications.ToastNotificationManager, Windows.UI.Notifications, ContentType = WindowsRuntime] | Out-Null
[Windows.Data.Xml.Dom.XmlDocument, Windows.Data.Xml.Dom.XmlDocument, ContentType = WindowsRuntime] | Out-Null
$x = New-Object Windows.Data.Xml.Dom.XmlDocument
$x.LoadXml('<toast><visual><binding template="ToastGeneric"><text/><text/></binding></visual><audio silent="true"/></toast>')
$t = $x.GetElementsByTagName('text')
$t.Item(0).InnerText = $env:CPM_TITLE
$t.Item(1).InnerText = $env:CPM_BODY
$app = '{1AC14E77-02E7-4E5D-B744-2EB1AE5198B7}\WindowsPowerShell\v1.0\powershell.exe'
[Windows.UI.Notifications.ToastNotificationManager]::CreateToastNotifier($app).Show([Windows.UI.Notifications.ToastNotification]::new($x))
"#;

// The sound plays on another thread, so the process must outlive it.
const SOUND: &str = "[System.Media.SystemSounds]::Asterisk.Play(); Start-Sleep -Milliseconds 1200";

/// Shows a toast and/or plays a sound without blocking the caller.
pub fn send(title: &str, body: &str, toast: bool, sound: bool) {
    if !toast && !sound {
        return;
    }
    let mut script = String::from("$ErrorActionPreference = 'SilentlyContinue'\n");
    if toast {
        script.push_str(TOAST);
    }
    if sound {
        script.push_str(SOUND);
    }
    let wslenv = match env::var("WSLENV") {
        Ok(old) if !old.is_empty() => format!("{old}:CPM_TITLE:CPM_BODY"),
        _ => "CPM_TITLE:CPM_BODY".into(),
    };
    let (title, body) = (title.to_owned(), body.to_owned());
    thread::spawn(move || {
        let _ = Command::new("powershell.exe")
            .args(["-NoProfile", "-NonInteractive", "-Command", &script])
            .env("CPM_TITLE", title)
            .env("CPM_BODY", body)
            .env("WSLENV", wslenv)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
    });
}

#[cfg(test)]
mod tests {
    /// Fires a real toast and sound: `cargo test -- --ignored`.
    #[test]
    #[ignore = "shows a toast and plays a sound"]
    fn fires_a_real_alert() {
        super::send("Claude Project Manager", "Test: session done", true, true);
        std::thread::sleep(std::time::Duration::from_secs(4));
    }
}
