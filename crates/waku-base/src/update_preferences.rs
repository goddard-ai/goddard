//! File-backed preferences for the Windows updater.

use std::io::Write as _;
use std::path::Path;

/// Sparkle's macOS default is to check automatically; match it, and treat
/// an unreadable or absent file as "not answered yet".
pub fn read_automatic_preference(path: &Path) -> bool {
    let Ok(contents) = std::fs::read_to_string(path) else {
        return true;
    };
    serde_json::from_str::<serde_json::Value>(&contents)
        .ok()
        .and_then(|value| value.get("automatic")?.as_bool())
        .unwrap_or(true)
}

/// Persist the automatic check setting through a sibling temporary file.
pub fn write_automatic_preference(path: &Path, enabled: bool) {
    let Some(directory) = path.parent() else {
        return;
    };
    if std::fs::create_dir_all(directory).is_err() {
        return;
    }
    // Replace through a temporary file so a crash mid-write cannot leave
    // the preference unreadable.
    let temporary = path.with_extension("json.tmp");
    let written = std::fs::File::create(&temporary).and_then(|mut file| {
        file.write_all(format!("{{\n  \"automatic\": {enabled}\n}}\n").as_bytes())?;
        file.sync_all()
    });
    if written.is_ok() {
        let _ = std::fs::rename(&temporary, path);
    } else {
        let _ = std::fs::remove_file(&temporary);
    }
}

#[cfg(test)]
mod host_tests {
    use super::*;

    #[test]
    fn an_absent_preference_file_leaves_automatic_checks_on() {
        let directory = std::env::temp_dir().join(format!(
            "goddard-updater-preference-{}",
            uuid::Uuid::new_v4()
        ));
        let path = directory.join("updater.json");

        assert!(read_automatic_preference(&path));

        write_automatic_preference(&path, false);
        assert!(!read_automatic_preference(&path));
        write_automatic_preference(&path, true);
        assert!(read_automatic_preference(&path));
        let stored: serde_json::Value = serde_json::from_slice(&std::fs::read(&path).unwrap())
            .expect("replacement preference must contain valid JSON");
        assert_eq!(stored["automatic"], true);

        std::fs::remove_dir_all(&directory).unwrap();
    }
}
