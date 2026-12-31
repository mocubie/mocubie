//! Library-wide overrides for package processes. Never edit the host environment.
use crate::{Store, secret, sensitive_environment_value};
use anyhow::{Context, Result, anyhow};
use serde_json::{Value, json};
use std::collections::HashSet;

const KEY: &str = "appEnvironment";

/// Identify the first invalid row before folding the editor's rows into a map.
/// Names follow the portable shell identifier syntax. Values are literal.
pub fn validate_app_environment(entries: &[(String, String)]) -> Result<(), (usize, &'static str)> {
    let mut names = HashSet::new();
    for (index, (name, value)) in entries.iter().enumerate() {
        if name.is_empty()
            || !name
                .bytes()
                .enumerate()
                .all(|(i, c)| c == b'_' || c.is_ascii_alphabetic() || (i > 0 && c.is_ascii_digit()))
        {
            return Err((
                index,
                "Use letters, digits and underscores. Start with a letter or underscore.",
            ));
        }
        let key = if cfg!(windows) {
            name.to_ascii_uppercase()
        } else {
            name.clone()
        };
        if matches!(
            key.as_str(),
            "MOCUBIE_HOME" | "NODE_OPTIONS" | "NODE_PATH" | "PYTHONHOME" | "PYTHONPATH"
        ) {
            return Err((index, "This name is reserved for runtime isolation."));
        }
        if !names.insert(key) {
            return Err((index, "This variable name is already in use."));
        }
        if value.contains(['\0', '\r', '\n']) {
            return Err((index, "Enter a single-line value without NUL characters."));
        }
    }
    Ok(())
}

fn check(entries: &[(String, String)]) -> Result<()> {
    validate_app_environment(entries)
        .map_err(|(row, message)| anyhow!("App environment variable {}: {message}", row + 1))
}

impl Store {
    /// Read once per request so helpers and the queued entry share a snapshot.
    pub fn app_environment(&self) -> Result<Vec<(String, String)>> {
        let prefs = self.preferences()?;
        let Some(stored) = prefs.get(KEY) else {
            return Ok(Vec::new());
        };
        let mut entries = Vec::new();
        for (name, data) in stored.as_object().context("Invalid app environment")? {
            let value = match data {
                Value::String(value) => value.clone(),
                _ => secret::open(
                    data.get("protected")
                        .context("Invalid app environment value")?,
                )
                .context("Cannot read a protected app environment variable")?,
            };
            entries.push((name.clone(), value));
        }
        check(&entries)?;
        Ok(entries)
    }

    /// Validate and protect the complete draft before replacing any saved rows.
    pub fn set_app_environment(&self, entries: &[(String, String)]) -> Result<()> {
        check(entries)?;
        let mut stored = json!({});
        for (name, value) in entries {
            stored[name] = if sensitive_environment_value(name, value) && !value.is_empty() {
                json!({"protected": secret::seal(value)?})
            } else {
                json!(value)
            };
        }
        self.set_preference(KEY, stored)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Scratch;

    fn pair(key: &str, value: &str) -> (String, String) {
        (key.to_owned(), value.to_owned())
    }

    #[test]
    fn names_and_values_are_checked_before_saving() -> Result<()> {
        let scratch = Scratch::new(&std::env::temp_dir())?;
        let store = Store::new(&scratch.0)?;
        store.set_preference("dark", json!(true))?;
        assert!(store.app_environment()?.is_empty());
        let rows = vec![
            pair("HTTP_PROXY", "http://localhost:8080"),
            pair("HF_ENDPOINT", "https://example.test"),
            pair("_LITERAL_2", " =%PATH% $HOME \\❄ "),
            pair("EMPTY", ""),
        ];
        store.set_app_environment(&rows)?;
        for key in [
            "",
            "1BAD",
            "A B",
            "A=B",
            "A\0B",
            "HTTP_PROXY",
            "NODE_OPTIONS",
            "NODE_PATH",
            "PYTHONHOME",
            "PYTHONPATH",
            "MOCUBIE_HOME",
        ] {
            let invalid = [rows[0].clone(), pair(key, "invalid")];
            assert_eq!(validate_app_environment(&invalid).unwrap_err().0, 1);
            assert!(store.set_app_environment(&invalid).is_err());
        }
        assert!(store.set_app_environment(&[pair("OK", "x\0y")]).is_err());
        assert!(store.set_app_environment(&[pair("OK", "x\ny")]).is_err());
        assert_eq!(store.app_environment()?, rows);
        store.set_app_environment(&[])?;
        assert!(store.app_environment()?.is_empty());
        assert_eq!(store.preferences()?["dark"], true);
        Ok(())
    }

    #[test]
    fn disk_values_cannot_bypass_validation() -> Result<()> {
        let scratch = Scratch::new(&std::env::temp_dir())?;
        let store = Store::new(&scratch.0)?;
        for invalid in [
            json!({"NODE_OPTIONS": "x"}),
            json!({"X":123}),
            json!({"X":"\0"}),
            json!([]),
        ] {
            store.set_preference(KEY, invalid)?;
            assert!(store.app_environment().is_err());
        }
        let twins = [pair("HTTP_PROXY", "one"), pair("http_proxy", "two")];
        assert_eq!(validate_app_environment(&twins).is_err(), cfg!(windows));
        Ok(())
    }

    #[cfg(any(windows, target_os = "macos"))]
    #[test]
    fn protected_values_round_trip_without_plaintext() -> Result<()> {
        let scratch = Scratch::new(&std::env::temp_dir())?;
        let store = Store::new(&scratch.0)?;
        let rows = vec![
            pair("HTTP_PROXY", "http://alice:example@localhost:8888"),
            pair("DEMO_TOKEN", "sample-token"),
        ];
        store.set_app_environment(&rows)?;
        let raw = store.preferences()?.to_string();
        assert!(!raw.contains("alice") && !raw.contains("sample-token"));
        assert_eq!(store.app_environment()?, rows);
        Ok(())
    }
}
