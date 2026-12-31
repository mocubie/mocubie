//! Package documentation shared by static validation and native navigation.
use anyhow::{Context, Result, bail};
use markdown::{ParseOptions, mdast::Node};
use regex::Regex;
use serde_json::Value;
use std::{
    collections::{BTreeMap, HashMap, HashSet},
    fs,
    ops::Range,
    sync::LazyLock,
};

use crate::{elements, entries, loader::Loader};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Heading {
    pub level: u8,
    pub title: String,
    pub anchor: Option<String>,
    /// Half-open byte range of the original heading, excluding its line ending.
    pub start: usize,
    pub end: usize,
    /// Only the literal "{#id}" token, so renderers can retain inline formatting.
    pub marker: Option<Range<usize>>,
}

/// Use Markdown structure to exclude code, HTML blocks and ordinary paragraphs.
/// Check the literal source too: escapes and entities must not create anchors.
pub fn headings(markdown: &str) -> Result<Vec<Heading>> {
    static MARKER: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"\s(\{#([A-Za-z][A-Za-z0-9_-]*)\})\s*$").unwrap());

    let source = markdown.strip_prefix('\u{feff}').unwrap_or(markdown);
    let offset = markdown.len() - source.len();
    let root = markdown::to_mdast(source, &ParseOptions::gfm())
        .map_err(|err| anyhow::anyhow!("Cannot parse Markdown: {err}"))?;
    let mut stack = vec![&root];
    let mut output = vec![];
    let mut ids = HashMap::new();
    while let Some(node) = stack.pop() {
        let Node::Heading(h) = node else {
            if let Some(children) = node.children() {
                stack.extend(children.iter().rev());
            }
            continue;
        };
        let pos = h
            .position
            .as_ref()
            .context("Missing Markdown source position")?;
        let first = offset + pos.start.offset;
        let last = offset + pos.end.offset;
        let mut title = node.to_string();
        let mut marker = None;
        let mut anchor = None;
        if pos.start.line == pos.end.line
            && markdown[first..last].trim_start().starts_with('#')
            && let Some(Node::Text(text)) = h.children.last()
            && let Some(tail) = &text.position
            && let Some(captures) = MARKER.captures(&markdown[first..offset + tail.end.offset])
        {
            let token = captures.get(1).unwrap();
            let id = captures.get(2).unwrap().as_str();
            let line = pos.start.line;
            if let Some(previous) = ids.insert(id, line) {
                bail!("Duplicate anchor '{id}' at line {line} (first declared at line {previous})");
            }
            marker = Some(first + token.start()..first + token.end());
            anchor = Some(id.to_owned());
            if let Some(label) = title.trim_end().strip_suffix(token.as_str()) {
                title = label.trim_end().to_owned();
            }
        }
        output.push(Heading {
            level: h.depth,
            title: title.lines().collect::<Vec<_>>().join(" "),
            anchor,
            start: markdown[..first].rfind(['\n', '\r']).map_or(0, |n| n + 1),
            end: markdown[last..]
                .find(['\n', '\r'])
                .map_or(markdown.len(), |n| last + n),
            marker,
        });
    }
    Ok(output)
}

/// Check resolved targets after source expansion and whole-property overrides.
/// Group inherited uses together so each missing section is reported once per body.
pub(crate) fn check<'a>(loader: &Loader, manifest: &'a Value, full: bool) -> Result<Vec<String>> {
    let mut targets: HashMap<_, BTreeMap<&str, Vec<String>>> = elements(&manifest["docs"])
        .filter_map(|doc| Some((doc["id"].as_str()?, BTreeMap::new())))
        .collect();
    let mut check = |entry: &'a Value, path: &str| -> Result<()> {
        let Some(help) = entry.get("help") else {
            return Ok(());
        };
        let doc = help["doc"].as_str().unwrap();
        let refs = targets.get_mut(doc).with_context(|| {
            format!(
                "{}: unknown document ID '{doc}'",
                loader.location(&format!("{path}/help/doc"))
            )
        })?;
        if full && let Some(anchor) = help["anchor"].as_str() {
            let path = path.trim_start_matches('/').replace('/', ".");
            refs.entry(anchor)
                .or_default()
                .push(format!("{path}.help.anchor"));
        }
        Ok(())
    };
    for area in ["/definitions", "/settings/fields"] {
        if let Some(fields) = manifest.pointer(area) {
            for (name, field) in entries(fields) {
                check(field, &format!("{area}/{name}"))?;
            }
        }
    }
    for area in ["/apps", "/settings/commands"] {
        if let Some(group) = manifest.pointer(area) {
            for (id, entry) in entries(group) {
                if area == "/apps" {
                    check(entry, &format!("{area}/{id}"))?;
                }
                for section in ["inputs", "params"] {
                    for (name, field) in entries(&entry[section]) {
                        check(field, &format!("{area}/{id}/{section}/{name}"))?;
                    }
                }
            }
        }
    }
    let mut warnings = vec![];
    for (i, doc) in elements(&manifest["docs"]).enumerate() {
        let path = doc["path"].as_str().unwrap();
        let file = loader
            .resource(path)
            .with_context(|| format!("docs[{i}].path"))?;
        if !full {
            continue;
        }
        let source = fs::read_to_string(file).with_context(|| format!("cannot read {path}"))?;
        let anchors: HashSet<_> = headings(&source)
            .with_context(|| path.to_owned())?
            .into_iter()
            .filter_map(|heading| heading.anchor)
            .collect();
        if let Some(refs) = doc["id"].as_str().and_then(|id| targets.get(id)) {
            for (id, locations) in refs {
                if !anchors.contains(*id) {
                    warnings.push(format!(
                        "{}: missing anchor '{id}' in {path}",
                        locations.join(", ")
                    ));
                }
            }
        }
    }
    Ok(warnings)
}

#[cfg(test)]
mod tests {
    use super::headings;

    #[test]
    fn original_byte_ranges_preserve_markdown_and_non_ascii_text() {
        let source = "\u{feff}# Title\r\n\r\n  ## **Café** 🌐 &amp; `code` {#Quiz-1_a} ##  \r\nDetails\n###### End {#quiz-1_a}";
        let index = headings(source).unwrap();
        assert_eq!(index.len(), 3);
        assert_eq!(index[0].start, 0);
        assert_eq!(index[0].title, "Title");
        assert!(index[0].anchor.is_none());
        let entry = &index[1];
        assert_eq!(entry.level, 2);
        assert_eq!(entry.title, "Café 🌐 & code");
        assert_eq!(entry.anchor.as_deref(), Some("Quiz-1_a"));
        let range = entry.marker.clone().unwrap();
        assert_eq!(&source[range], "{#Quiz-1_a}");
        assert_eq!(
            &source[entry.start..entry.end],
            source.lines().nth(2).unwrap()
        );
        assert_eq!(index[2].end, source.len());
        assert_eq!(index[2].level, 6);
        assert_eq!(index[2].anchor.as_deref(), Some("quiz-1_a"));
    }

    #[test]
    fn anchors_require_a_literal_trailing_marker_on_an_atx_heading() {
        let source = r#"Text {#example}

    # Indented code {#example}

~~~md
# Fenced {#example}
~~~

````
```
# Longer fence {#example}
````

####### Too deep {#example}

Unmarked {#example}
---

# Inline `{#example}`
# No space{#example}
# Middle {#example} words
# Invalid {#1test}
# Escaped \{#example}
# Encoded &#123;#example}
# Actual {#example}
"#;
        let index = headings(source).unwrap();
        assert_eq!(index.len(), 8);
        assert!(
            index[..7]
                .iter()
                .all(|h| h.anchor.is_none() && h.marker.is_none())
        );
        assert_eq!(index[7].anchor.as_deref(), Some("example"));
        assert_eq!(index[1].title, "Inline {#example}");
    }
}
