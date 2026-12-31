//! The package handed to a session owns its requested language and message
//! snapshot. A language change never mutates an in-flight invocation.
use crate::{Package, Store, manifest};
use anyhow::{Result, ensure};
use serde_json::Value;
use std::{path::PathBuf, sync::Arc};

pub fn requested_locale(preferences: &Value) -> String {
    preferences["locale"]
        .as_str()
        .filter(|s| !s.is_empty() && *s != "system")
        .map(str::to_owned)
        .or_else(sys_locale::get_locale)
        .unwrap_or_else(|| "en".into())
        .replace('_', "-")
}

impl Store {
    pub fn locale(&self) -> Result<String> {
        Ok(requested_locale(&self.preferences()?))
    }
}

#[derive(Clone, Debug, Default)]
pub struct PackageLanguage {
    requested: String,
    original: Arc<Value>,
    messages: Arc<Value>,
}

impl Package {
    fn resolved(root: PathBuf, development: bool, locale: &str, view: manifest::Localized) -> Self {
        Self {
            root,
            development,
            manifest: view.manifest,
            language: PackageLanguage {
                requested: locale.into(),
                original: Arc::new(view.original),
                messages: Arc::new(view.messages),
            },
        }
    }

    pub(crate) fn from_validated(
        root: PathBuf,
        development: bool,
        locale: &str,
        expected: &Value,
    ) -> Result<Self> {
        let view = manifest::load_localized(&root, locale)?;
        ensure!(
            &view.original == expected,
            "Package changed during validation"
        );
        Ok(Self::resolved(root, development, locale, view))
    }

    pub(crate) fn read_installed(root: PathBuf, locale: &str) -> Result<Self> {
        let view = manifest::load_localized(&root, locale)?;
        Ok(Self::resolved(root, false, locale, view))
    }

    /// Re-read only the requested language chain. Never implicitly replace a
    /// development session's code declaration or field definitions.
    pub fn translated(&self, locale: &str) -> Result<Self> {
        if self.locale() == locale {
            return Ok(self.clone());
        }
        let view = manifest::load_localized(&self.root, locale)?;
        ensure!(
            &view.original == self.original(),
            "Manifest changed. Reload the package before changing its language"
        );
        Ok(Self::resolved(
            self.root.clone(),
            self.development,
            locale,
            view,
        ))
    }

    pub fn original(&self) -> &Value {
        if self.language.original.is_null() {
            &self.manifest
        } else {
            &self.language.original
        }
    }

    pub fn locale(&self) -> &str {
        &self.language.requested
    }

    pub(crate) fn messages(&self) -> &Value {
        &self.language.messages
    }

    pub(crate) fn matches_source(&self) -> Result<bool> {
        let source = manifest::load(&self.root)?;
        Ok(source == *self.original())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn defaults_to_the_os_locale_and_retains_specific_requests() {
        let system = requested_locale(&Value::Null);
        assert!(!system.is_empty());
        assert_eq!(system, requested_locale(&json!({"locale":"system"})));
        assert_eq!(requested_locale(&json!({"locale":"ja_JP"})), "ja-JP");
        assert_eq!(
            requested_locale(&json!({"locale":"zh-Hant-TW"})),
            "zh-Hant-TW"
        );
    }
}
