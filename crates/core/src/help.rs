//! Offline help uses the same localized declarations and Markdown index as validation.
use crate::{Package, array, manifest};
use anyhow::{Context, Result, ensure};
use serde_json::Value;
use std::{fs, ops::Range, path::PathBuf};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Key {
    Id(String),
    Path(String),
}

#[derive(Clone, Debug)]
pub struct Target {
    pub key: Key,
    pub anchor: Option<String>,
}

impl Target {
    /// A reference names an ID only. Anonymous documents are reached via the catalog.
    pub fn reference(value: &Value) -> Option<Self> {
        Some(Self {
            key: Key::Id(value.get("doc")?.as_str()?.into()),
            anchor: value["anchor"].as_str().map(String::from),
        })
    }
}

#[derive(Clone, Debug)]
pub struct Document {
    pub key: Key,
    pub title: String,
    source: Source,
}

#[derive(Clone, Debug)]
enum Source {
    File { root: PathBuf, path: String },
    Embedded(&'static str),
}

impl Package {
    /// The language resolver has already picked each logical document in declaration order.
    pub fn help_documents(&self) -> Vec<Document> {
        array(&self.manifest["docs"])
            .filter_map(|doc| {
                let path = doc["path"].as_str()?;
                Some(Document {
                    key: doc["id"]
                        .as_str()
                        .map_or_else(|| Key::Path(path.into()), |id| Key::Id(id.into())),
                    title: doc["title"].as_str()?.into(),
                    source: Source::File {
                        root: self.root.clone(),
                        path: path.into(),
                    },
                })
            })
            .collect()
    }
}

pub fn resolve(docs: &[Document], target: Option<&Target>) -> Option<usize> {
    match target {
        Some(target) => docs.iter().position(|d| d.key == target.key),
        None => (docs.len() == 1).then_some(0),
    }
}

impl Document {
    pub fn embedded(id: &str, title: &str, text: &'static str) -> Self {
        Self {
            key: Key::Id(id.into()),
            title: title.into(),
            source: Source::Embedded(text),
        }
    }

    /// Recheck containment on every open. A developer may have replaced the file
    /// with a link since validation. Never read a path supplied by a help request.
    pub fn read(&self) -> Result<Manual> {
        let source = match &self.source {
            Source::Embedded(text) => (*text).to_owned(),
            Source::File { root, path } => {
                let root = fs::canonicalize(root)?;
                let file = fs::canonicalize(root.join(path))?;
                ensure!(
                    file.starts_with(&root) && file.is_file(),
                    "Expected a document inside the package"
                );
                fs::read_to_string(file).with_context(|| path.clone())?
            }
        };
        let normalized = source.trim_start_matches('\u{feff}').replace("\r\n", "\n");
        Manual::parse(if normalized.contains('\r') {
            normalized.replace('\r', "\n")
        } else {
            normalized
        })
    }
}

pub struct Manual {
    pub text: String,
    pub sections: Vec<Section>,
}

#[derive(Debug)]
pub struct Section {
    pub title: String,
    pub level: u8,
    pub anchor: Option<String>,
    /// Byte range in the displayed Markdown after stripping explicit markers.
    pub source: Range<usize>,
}

impl Manual {
    fn parse(source: String) -> Result<Self> {
        let headings = manifest::help::headings(&source)?;
        let mut text = String::with_capacity(source.len());
        let mut sections = Vec::with_capacity(headings.len());
        let mut cursor = 0;
        for h in headings {
            let start = text.len() + h.start - cursor;
            if let Some(marker) = h.marker {
                text.push_str(&source[cursor..marker.start]);
                cursor = marker.end;
            }
            let end = text.len() + h.end - cursor;
            sections.push(Section {
                title: h.title,
                level: h.level,
                anchor: h.anchor,
                source: start..end,
            });
        }
        text.push_str(&source[cursor..]);
        Ok(Self { text, sections })
    }

    pub fn locate(&self, anchor: &str) -> Option<usize> {
        self.sections
            .iter()
            .position(|h| h.anchor.as_deref() == Some(anchor))
    }

    pub fn section_at(&self, offset: usize) -> Option<usize> {
        self.sections
            .partition_point(|h| h.source.start <= offset)
            .checked_sub(1)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn localized_guide_rechecks_paths_and_does_not_fall_back_on_missing_chapters() {
        let temp = crate::Scratch::new(&std::env::temp_dir()).unwrap();
        let root = temp.0.join("package");
        fs::create_dir(&root).unwrap();
        fs::write(
            root.join("manifest.yaml"),
            r#"
manifest: 1
hostApi: "^0.1.0"
id: org.test.guide
version: "1.0.0"
name: Demo
runtime: {type: python, version: ">=3.10"}
defaultLocale: en
apps:
  run: {name: Run, entry: run.py, help: {doc: guide, anchor: action}}
docs:
  - {id: guide, locale: en, title: Guide, path: guide.md}
  - {id: guide, locale: fr, title: Guide, path: guide.fr.md}
"#,
        )
        .unwrap();
        fs::write(root.join("run.py"), "").unwrap();
        fs::write(root.join("guide.md"), "# Action {#action}").unwrap();
        fs::write(
            root.join("guide.fr.md"),
            "\u{feff}# Début\r\n## Suite {#next}",
        )
        .unwrap();
        let package = Package::load_development(&root, "fr-CA").unwrap();
        let mut docs = package.help_documents();
        assert_eq!(docs.len(), 1);
        let fr = docs[0].read().unwrap();
        assert_eq!(fr.locate("action"), None);
        assert_eq!(fr.locate("next"), Some(1));
        assert!(fr.text.starts_with("# Début\n"));
        let en = package.translated("en").unwrap().help_documents();
        assert_eq!(en[0].read().unwrap().locate("action"), Some(0));
        fs::write(temp.0.join("outside.md"), "# Outside").unwrap();
        let Source::File { path, .. } = &mut docs[0].source else {
            unreachable!()
        };
        *path = "../outside.md".into();
        assert!(docs[0].read().is_err());
    }

    #[test]
    fn anonymous_documents_can_only_be_browsed() {
        let pkg = Package {
            manifest: json!({"docs":[{"title":"Intro","path":"intro.md"},{"id":"guide","title":"Guide","path":"guide.md"}]}),
            root: "test".into(),
            development: true,
            language: Default::default(),
        };
        let docs = pkg.help_documents();
        assert_eq!(resolve(&docs, None), None);
        assert_eq!(resolve(&docs[..1], None), Some(0));
        let by_path = Target::reference(&json!({"doc":"intro.md"})).unwrap();
        assert_eq!(resolve(&docs, Some(&by_path)), None);
        let by_id = Target::reference(&json!({"doc":"guide","anchor":"read"})).unwrap();
        assert_eq!(resolve(&docs, Some(&by_id)), Some(1));
        assert_eq!(by_id.anchor.as_deref(), Some("read"));
        assert_eq!(resolve(&[], None), None);
    }

    #[test]
    fn section_offsets_follow_visible_markdown_even_for_repeated_titles() {
        let doc = Manual::parse(
            "Intro\n\n# Café {#First}\n\n`{#code}`\n\n## Café {#second}\n\n### Next\n".into(),
        )
        .unwrap();
        assert!(doc.text.contains("`{#code}`"));
        assert!(!doc.text.contains("{#First}"));
        assert_eq!(doc.locate("first"), None);
        assert_eq!(doc.locate("second"), Some(1));
        assert_eq!(doc.section_at(0), None);
        for (i, h) in doc.sections.iter().enumerate() {
            assert_eq!(doc.section_at(h.source.start), Some(i));
            assert_eq!(
                doc.text[h.source.clone()].trim(),
                ["# Café", "## Café", "### Next"][i]
            );
        }
    }
}
