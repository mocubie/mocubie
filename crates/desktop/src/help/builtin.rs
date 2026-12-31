//! A single document keeps navigation and search continuous across chapters.
use super::{Document, chinese_ui, t};

macro_rules! book {
    ($suffix:literal) => {
        concat!(
            include_str!(concat!("../../../../docs/user/getting-started", $suffix)),
            "\n\n",
            include_str!(concat!("../../../../docs/user/apps", $suffix)),
            "\n\n",
            include_str!(concat!("../../../../docs/user/tasks", $suffix)),
            "\n\n",
            include_str!(concat!("../../../../docs/user/packages", $suffix)),
            "\n\n",
            include_str!(concat!("../../../../docs/user/settings", $suffix)),
            "\n\n",
            include_str!(concat!("../../../../docs/user/troubleshooting", $suffix))
        )
    };
}

pub(super) fn guide(locale: &str) -> Document {
    let text = if chinese_ui(locale) {
        book!(".zh-CN.md")
    } else {
        book!(".md")
    };
    Document::embedded("user-guide", t("User guide"), text)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn editions_share_anchors_and_fall_back_to_english() {
        let en = guide("en").read().unwrap();
        let zh = guide("zh-CN").read().unwrap();
        assert_ne!(en.text, zh.text);
        assert_eq!(guide("zh_Hans_CN").read().unwrap().text, zh.text);
        assert_eq!(guide("ja-JP").read().unwrap().text, en.text);
        assert_eq!(en.sections.iter().filter(|s| s.level == 1).count(), 6);
        assert_eq!(en.sections.len(), zh.sections.len());
        for (a, b) in en.sections.iter().zip(&zh.sections) {
            assert!(a.anchor.is_some());
            assert_eq!((a.level, &a.anchor), (b.level, &b.anchor));
        }
    }
}
