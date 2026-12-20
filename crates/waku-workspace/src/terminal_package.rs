use std::{fs::File, io::Read, path::Path};

// A terminal label must not read an arbitrarily large manifest into memory.
const MAX_MANIFEST_BYTES: u64 = 1024 * 1024;

fn contents(path: &Path) -> Option<String> {
    let mut text = String::new();
    File::open(path)
        .ok()?
        .take(MAX_MANIFEST_BYTES + 1)
        .read_to_string(&mut text)
        .ok()?;
    (text.len() <= MAX_MANIFEST_BYTES as usize).then_some(text)
}

fn name(value: &str) -> Option<String> {
    let value = value.trim();
    (!value.is_empty()).then(|| value.to_owned())
}

// Keep the manifest order and ancestor search in sync with the GPUI terminal.
pub(crate) fn nearest_package_name(directory: &Path) -> Option<String> {
    for ancestor in directory.ancestors() {
        if let Some(text) = contents(&ancestor.join("package.json"))
            && let Ok(json) = serde_json::from_str::<serde_json::Value>(&text)
            && let Some(found) = json
                .get("name")
                .and_then(|value| value.as_str())
                .and_then(name)
        {
            return Some(found);
        }
        if let Some(text) = contents(&ancestor.join("Cargo.toml"))
            && let Ok(manifest) = text.parse::<toml::Value>()
            && let Some(found) = manifest
                .get("package")
                .and_then(|package| package.get("name"))
                .and_then(toml::Value::as_str)
                .and_then(name)
        {
            return Some(found);
        }
        if let Some(text) = contents(&ancestor.join("pubspec.yaml"))
            && let Some(found) = pubspec_package_name(&text)
        {
            return Some(found);
        }
    }
    None
}

fn pubspec_package_name(contents: &str) -> Option<String> {
    contents.lines().find_map(|line| {
        let value = line.strip_prefix("name:")?.trim();
        if let Some(quote) = value.chars().next().filter(|c| matches!(c, '"' | '\'')) {
            name(value[quote.len_utf8()..].split_once(quote)?.0)
        } else {
            name(value.split('#').next()?)
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn nearest_manifest_wins_and_invalid_names_fall_back() {
        let root = std::env::temp_dir().join(format!("terminal-package-{}", uuid::Uuid::new_v4()));
        let child = root.join("child/src");
        fs::create_dir_all(&child).unwrap();
        fs::write(root.join("package.json"), r#"{"name":"@scope/parent"}"#).unwrap();
        fs::write(
            root.join("child/Cargo.toml"),
            "[package]\nname = 'child' # comment\n",
        )
        .unwrap();
        assert_eq!(nearest_package_name(&child).as_deref(), Some("child"));
        fs::write(
            child.join("pubspec.yaml"),
            "dependencies:\n  name: wrong\nname: 'dart_child' # comment\n",
        )
        .unwrap();
        assert_eq!(nearest_package_name(&child).as_deref(), Some("dart_child"));
        fs::write(child.join("pubspec.yaml"), "name: ''\n").unwrap();
        fs::write(child.join("package.json"), "not json").unwrap();
        assert_eq!(nearest_package_name(&child).as_deref(), Some("child"));
        fs::write(root.join("child/Cargo.toml"), "[workspace]\nmembers = []\n").unwrap();
        assert_eq!(
            nearest_package_name(&child).as_deref(),
            Some("@scope/parent")
        );
        fs::remove_dir_all(root).unwrap();
    }
}
