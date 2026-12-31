//! File pickers consume the localized field snapshot. The shell's filter
//! index is one-based and refers to this snapshot, never to a translated name.
use super::*;

#[cfg(windows)]
mod native;

type Paths = anyhow::Result<Option<Vec<PathBuf>>>;

pub(super) fn prompt(
    spec: &Value,
    dir: bool,
    batch: bool,
    _window: &Window,
    cx: &mut App,
) -> Task<Paths> {
    let save = spec["mode"] == "save" && !dir;
    let multiple = spec["multiple"] == true && !(dir && batch);
    #[cfg(windows)]
    if !dir && (spec.get("filters").is_some() || spec.get("extensions").is_some()) {
        return match native::prompt(_window, spec, save, multiple) {
            Ok(receiver) => cx
                .background_executor()
                .spawn(async move { receiver.recv().await? }),
            Err(error) => Task::ready(Err(error)),
        };
    }
    if save {
        let dialog = cx.prompt_for_new_path(&std::env::current_dir().unwrap_or_default(), None);
        cx.background_executor()
            .spawn(async move { Ok(dialog.await??.map(|path| vec![path])) })
    } else {
        let dialog = cx.prompt_for_paths(path_picker(dir, multiple));
        cx.background_executor().spawn(async move { dialog.await? })
    }
}

#[cfg(any(windows, test))]
struct Filter {
    name: String,
    pattern: String,
    extension: String,
}

#[cfg(any(windows, test))]
impl Filter {
    fn new(name: &str, extensions: &Value) -> anyhow::Result<Self> {
        anyhow::ensure!(!name.contains('\0'), "Invalid file filter name");
        let mut pattern = String::new();
        for ext in array(extensions) {
            let ext = ext.as_str().unwrap_or_default();
            anyhow::ensure!(
                !ext.is_empty() && !ext.contains([';', '*', '?', '/', '\\', '\0']),
                "Invalid file extension"
            );
            if !pattern.is_empty() {
                pattern.push(';');
            }
            pattern.push_str("*.");
            pattern.push_str(ext);
        }
        anyhow::ensure!(!pattern.is_empty(), "Missing file extensions");
        Ok(Self {
            name: name.to_owned(),
            pattern,
            extension: text(&extensions[0]),
        })
    }

    fn groups(spec: &Value) -> anyhow::Result<Vec<Self>> {
        if let Some(ext) = spec.get("extensions") {
            return Ok(vec![Self::new(t("Supported files"), ext)?]);
        }
        array(&spec["filters"])
            .iter()
            .map(|f| Self::new(f["name"].as_str().unwrap_or_default(), &f["extensions"]))
            .collect()
    }

    fn complete(groups: &[Self], selected: u32, mut path: PathBuf) -> anyhow::Result<PathBuf> {
        if path.extension().is_none() {
            let group = selected
                .checked_sub(1)
                .and_then(|i| groups.get(i as usize))
                .ok_or_else(|| anyhow::anyhow!("Invalid file filter selection"))?;
            path.set_extension(&group.extension);
        }
        Ok(path)
    }
}

#[cfg(test)]
mod tests {
    use super::{Filter, PathBuf, json};

    #[test]
    fn localized_filter_names_and_extension_order_come_from_the_field() {
        let groups = Filter::groups(&json!({"filters":[
            {"id":"media","name":"Tous les fichiers","extensions":["mp4","mkv","wav"]},
            {"id":"audio","name":"Audio","extensions":["wav","mp3"]},
            {"name":"Original","extensions":["mkv"]}
        ]}))
        .unwrap();
        assert_eq!(
            groups.iter().map(|g| g.name.as_str()).collect::<Vec<_>>(),
            ["Tous les fichiers", "Audio", "Original"]
        );
        assert_eq!(groups[0].pattern, "*.mp4;*.mkv;*.wav");
        assert_eq!(groups[1].pattern, "*.wav;*.mp3");
        let complete = |index, path: &str| Filter::complete(&groups, index, path.into());
        assert_eq!(complete(2, "out").unwrap(), PathBuf::from("out.wav"));
        assert_eq!(complete(1, "out").unwrap(), PathBuf::from("out.mp4"));
        assert_eq!(complete(3, "out").unwrap(), PathBuf::from("out.mkv"));
        assert_eq!(complete(2, "out.MP3").unwrap(), PathBuf::from("out.MP3"));
        assert!(complete(0, "out").is_err());
        assert!(complete(4, "out").is_err());
    }

    #[test]
    fn extension_only_fields_create_one_filter_with_literal_suffixes() {
        let groups = Filter::groups(&json!({"extensions":["srt","ass"]})).unwrap();
        assert_eq!(groups.len(), 1);
        assert_eq!(groups[0].pattern, "*.srt;*.ass");
        assert!(Filter::groups(&json!({"extensions":["mp4;*.*"]})).is_err());
        assert!(Filter::groups(&json!({"extensions":["mp4\u{0}"]})).is_err());
    }
}
