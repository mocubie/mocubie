use std::{collections::HashSet, sync::LazyLock};

use anyhow::{Result, ensure};
use regex::Regex;

// BCP 47 syntax. Package validation must stay offline, so accept well-formed
// language tags without requiring an up-to-date registry of assigned subtags.
static TAG: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(?x)
^ (?:
    (?: [a-z]{2,3} (?:-[a-z]{3}){0,3} | [a-z]{4,8} )
    (?:-[a-z]{4})? (?:-(?:[a-z]{2}|[0-9]{3}))?
    (?<variants>(?:-(?:[a-z0-9]{5,8}|[0-9][a-z0-9]{3}))*)
    (?<extensions>(?:-[a-wy-z0-9](?:-[a-z0-9]{2,8})+)*)
    (?:-x(?:-[a-z0-9]{1,8})+)?
  | x(?:-[a-z0-9]{1,8})+
  | en-gb-oed | i-(?:ami|bnn|default|enochian|hak|klingon|lux|mingo|navajo|pwn|tao|tay|tsu)
  | sgn-(?:be-fr|be-nl|ch-de)
) $",
    )
    .unwrap()
});

pub(super) fn validate(tag: &str) -> Result<()> {
    let lower = tag.to_ascii_lowercase();
    let Some(m) = TAG.captures(&lower) else {
        anyhow::bail!("invalid BCP 47 language tag {tag}");
    };
    let mut seen = HashSet::new();
    for part in m
        .name("variants")
        .into_iter()
        .flat_map(|s| s.as_str().split('-').skip(1))
        .chain(
            m.name("extensions")
                .into_iter()
                .flat_map(|s| s.as_str().split('-').filter(|s| s.len() == 1)),
        )
    {
        ensure!(seen.insert(part), "duplicate subtag {part} in {tag}");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn language_scripts_regions_variants_and_extensions() {
        for s in [
            "fr",
            "es-419",
            "ZH-Hant-TW",
            "en-GB-oed",
            "zh-cmn-Hans-CN",
            "i-klingon",
            "x-private",
            "sl-Latn-SI-rozaj-biske-1994",
            "en-US-u-ca-gregory-x-news",
        ] {
            validate(s).unwrap();
        }
        for s in [
            "en_US",
            "a",
            "englishname",
            "en-",
            "fr--CA",
            "en-x",
            "de-DE-DE",
            "en-CA-a-fr-A-en",
            "de-1901-1901",
        ] {
            assert!(validate(s).is_err(), "{s}");
        }
    }
}
