use super::*;
use mocubie_core::PackageDates;

pub(super) fn copy_id(id: &str, w: &mut Window, cx: &mut App) {
    cx.write_to_clipboard(ClipboardItem::new_string(id.to_owned()));
    w.push_notification(
        component::notification::Notification::success(t("Package ID copied")),
        cx,
    );
}

fn languages(manifest: &Value) -> String {
    let mut tags = Vec::new();
    for tag in manifest["defaultLocale"]
        .as_str()
        .into_iter()
        .chain(entries(&manifest["locales"]).map(|(id, _)| id.as_str()))
    {
        if !tags
            .iter()
            .any(|known: &&str| known.eq_ignore_ascii_case(tag))
        {
            tags.push(tag);
        }
    }
    tags.into_iter()
        .map(|tag| match tag.to_ascii_lowercase().as_str() {
            "en" => "English",
            "zh-cn" => t("Chinese"),
            _ => tag,
        })
        .collect::<Vec<_>>()
        .join(" · ")
}

fn rows(
    m: &Value,
    development: bool,
    version: Option<&str>,
    dates: PackageDates,
) -> Vec<(&'static str, String)> {
    let (runtime, required) = runtime_details(m, &Value::Null);
    let mut rows = vec![
        ("Name", display_text(&m["name"])),
        ("Package ID", text(&m["id"])),
        ("Version", text(&m["version"])),
        ("Author", display_text(&m["author"])),
        (
            "Source",
            t(if development {
                "Development folder"
            } else {
                "ZIP archive"
            })
            .to_owned(),
        ),
        ("Languages", languages(m)),
        ("Manifest", text(&m["manifest"])),
        ("Host API", text(&m["hostApi"])),
        ("Required runtime", format!("{runtime} {required}")),
    ];
    if let Some(v) = version.filter(|v| !v.trim().is_empty()) {
        rows.push(("Current runtime", format!("{runtime} {v}")));
    }
    for (key, time) in [("Added on", dates.added), ("Last updated", dates.updated)] {
        if let Some(ts) = time.and_then(|n| jiff::Timestamp::from_second(n).ok()) {
            rows.push((
                key,
                ts.to_zoned_datetime(jiff::tz::TimeZone::system())
                    .strftime("%Y-%m-%d %H:%M")
                    .to_string(),
            ));
        }
    }
    rows.retain(|(_, value)| !value.trim().is_empty());
    rows
}

impl Library {
    pub(super) fn show_package_details(&self, version: Option<&str>, w: &mut Window, cx: &mut App) {
        let (pkg, dates) = if let Some(item) = self.selected_import() {
            let Some(pkg) = item.package() else { return };
            (pkg, item.record().map(|r| r.dates()).unwrap_or_default())
        } else {
            let Some(pkg) = self.packages.get(self.selected) else {
                return;
            };
            (pkg, self.store.package_dates(pkg).unwrap_or_default())
        };
        let fields = rows(&pkg.manifest, pkg.development, version, dates);
        let width = (w.bounds().size.width - px(48.)).min(px(520.));
        drop(dialog::prompt(t("Package details"), "").choose(
            w,
            cx,
            t("Close"),
            move |dialog, footer, _: &dialog::Reply<()>, cx| {
                let list =
                    v_flex()
                        .mt_2()
                        .w_full()
                        .min_w_0()
                        .children(fields.iter().enumerate().map(|(index, (key, value))| {
                            h_flex()
                                .w_full()
                                .min_w_0()
                                .min_h(px(36.))
                                .gap_2()
                                .when(index > 0, |row| {
                                    row.border_t_1().border_color(cx.theme().border)
                                })
                                .child(note(t(key), cx).w(px(128.)).flex_shrink_0())
                                .child(
                                    ui::one_line(
                                        ("package-detail", index),
                                        value.clone(),
                                        value.clone(),
                                        cx,
                                    )
                                    .flex_1()
                                    .text_size(ui::BODY_SIZE)
                                    .text_color(cx.theme().foreground),
                                )
                                .when(*key == "Package ID", |row| {
                                    let id = value.clone();
                                    row.child(
                                        action(
                                            "copy-package-id",
                                            Glyph::Copy,
                                            t("Copy package ID"),
                                            cx,
                                        )
                                        .on_click(move |_, w, cx| copy_id(&id, w, cx)),
                                    )
                                })
                        }));
                dialog.w(width).child(list).footer(footer)
            },
        ));
    }
}

fn usage_hint(name: &str, apps: impl Iterator<Item = String>) -> String {
    let mut lines = apps.peekable();
    if lines.peek().is_none() {
        return name.to_owned();
    }
    let mut hint = format!("{name}\n\n{}", t("Used by"));
    for app in lines {
        hint.push_str("\n• ");
        hint.push_str(&app);
    }
    hint
}

pub(super) fn program_hint(m: &Value, id: &str, name: &str) -> String {
    usage_hint(
        name,
        entries(&m["apps"])
            .filter(|(_, app)| array(&app["usesPrograms"]).iter().any(|key| key == id))
            .map(|(_, app)| display_text(&app["name"])),
    )
}

// Only show declared labels for simple static choices. More complex predicates
// can depend on multiple fields or a dynamic provider.
fn choice(app: &Value, condition: &Value) -> Option<String> {
    let (section, key) = condition["field"].as_str()?.split_once('.')?;
    if !matches!(section, "params" | "inputs") {
        return None;
    }
    let field = &app[section][key];
    let value = condition.get("equals")?;
    let option = array(&field["options"])
        .iter()
        .find(|item| item.get("value") == Some(value))?;
    Some(format!(
        "{} · {}",
        field["label"].as_str()?,
        option["label"].as_str()?
    ))
}

pub(super) fn group_hint(m: &Value, id: &str, name: &str) -> String {
    usage_hint(
        name,
        entries(&m["apps"]).filter_map(|(_, app)| {
            let mut matches = array(&app["requires"])
                .iter()
                .filter(|req| req.get("group").unwrap_or(req) == id);
            let first = matches.next()?;
            let title = display_text(&app["name"]);
            if first.get("when").is_none() || matches.clone().any(|r| r.get("when").is_none()) {
                return Some(title);
            }
            let condition = if matches.next().is_none() {
                choice(app, &first["when"])
            } else {
                None
            };
            Some(format!(
                "{title} ({})",
                condition.as_deref().unwrap_or(t("Conditional"))
            ))
        }),
    )
}

#[cfg(test)]
mod tests {
    use super::{PackageDates, group_hint, json, program_hint, rows};

    #[test]
    fn details_keep_declared_and_bound_runtimes_separate_and_skip_unknowns() {
        let m = json!({
            "name":"字幕工具", "id":"org.example.app", "manifest":1, "hostApi":"^0.1.0", "version":"1.1.0",
            "defaultLocale":"en", "locales":{"EN":"base.yaml", "fr-CA":"fr.yaml"},
            "runtime":{"type":"python","version":">=3.11"}, "author":" "
        });
        let fields = rows(&m, true, None, PackageDates::default());
        assert_eq!(fields[0], ("Name", "字幕工具".to_owned()));
        assert_eq!(fields[1], ("Package ID", "org.example.app".to_owned()));
        assert!(fields.contains(&("Languages", "English · fr-CA".to_owned())));
        assert!(fields.contains(&("Required runtime", "Python >=3.11".to_owned())));
        assert!(!fields.iter().any(|(k, _)| matches!(
            *k,
            "Author" | "Current runtime" | "Added on" | "Last updated"
        )));
        let dates = PackageDates {
            added: None,
            updated: Some(1_700_000_000),
        };
        let fields = rows(&m, false, Some("3.12.1"), dates);
        assert!(fields.contains(&("Current runtime", "Python 3.12.1".to_owned())));
        assert!(fields.iter().any(|(k, _)| *k == "Last updated"));
        assert!(!fields.iter().any(|(k, _)| *k == "Added on"));
    }

    #[test]
    fn hints_match_declarations_and_show_localized_static_choices_only() {
        let m = json!({"apps":{
            "split":{"name":"字幕拆分","requires":[{"group":"lang","when":{"field":"params.mode","equals":"auto"}}],
                "params":{"mode":{"label":"拆分方式","options":[{"value":"auto","label":"语言识别"}]}}},
            "extract":{"name":"提取字幕","usesPrograms":["probe"],"requires":["read"]},
            "other":{"name":"Other","requires":[{"group":"read","when":{"field":"params.mode","equals":"x"}},{"group":"read"}]}
        }});
        let hint = group_hint(&m, "lang", "多语言识别");
        assert!(hint.contains("字幕拆分 (拆分方式 · 语言识别)"));
        assert!(!hint.contains("auto"));
        let read = group_hint(&m, "read", "Reader");
        assert!(read.ends_with("• 提取字幕\n• Other"));
        let programs = program_hint(&m, "probe", "Probe");
        assert!(programs.ends_with("• 提取字幕"));
        assert!(!programs.contains("字幕拆分"));
        assert_eq!(program_hint(&m, "unused", "Helper"), "Helper");
        assert_eq!(group_hint(&m, "unused", "Other"), "Other");
    }
}
