use super::*;

// A mixed picker can contain both files and folders. Only check visible
// entries, and keep the result with the path when the list is reordered.
fn mixed_directory(path: &Path, w: &mut Window, cx: &mut App) -> bool {
    let state = w.use_keyed_state(Arc::<Path>::from(path), cx, |_, cx| {
        let path = path.to_owned();
        cx.spawn(async move |weak, cx| {
            if smol::unblock(move || path.is_dir()).await {
                let _ = weak.update(cx, |directory, cx| {
                    *directory = true;
                    cx.notify();
                });
            }
        })
        .detach();
        false
    });
    *state.read(cx)
}

fn classify(name: &str, directory: bool) -> (Glyph, Option<std::ops::Range<usize>>) {
    if directory {
        return (Glyph::Folder, None);
    }
    let Some(ext) = Path::new(name)
        .extension()
        .and_then(|ext| ext.to_str())
        .filter(|ext| !ext.is_empty())
    else {
        return (Glyph::File, None);
    };
    let glyph = match ext.to_ascii_lowercase().as_str() {
        "sup" | "idx" | "sub" | "srt" | "ass" | "ssa" | "vtt" | "webvtt" | "smi" | "mks" => {
            Glyph::Captions
        }
        "mp4" | "mkv" | "mov" | "avi" | "webm" | "m4v" | "mpeg" | "mpg" | "ts" | "m2ts" | "wmv"
        | "flv" => Glyph::Film,
        "mp3" | "wav" | "m4a" | "flac" | "ogg" | "aac" | "wma" | "opus" => Glyph::Music,
        "jpg" | "jpeg" | "jfif" | "png" | "webp" | "avif" | "heic" | "heif" | "tif" | "tiff"
        | "bmp" | "gif" | "ico" | "svg" => Glyph::Image,
        "pdf" | "doc" | "docx" | "ppt" | "pptx" | "txt" | "md" | "markdown" | "rtf" | "odt" => {
            Glyph::FileText
        }
        "xls" | "xlsx" | "csv" | "tsv" | "ods" => Glyph::FileSpreadsheet,
        "zip" | "rar" | "7z" | "tar" | "gz" | "xz" | "bz2" | "tgz" => Glyph::FileArchive,
        _ => Glyph::File,
    };
    (glyph, Some(name.len() - ext.len() - 1..name.len()))
}

pub(super) fn render(
    id: String,
    path: &str,
    directory: Option<bool>,
    w: &mut Window,
    cx: &mut App,
) -> impl IntoElement + use<> {
    let full = path.to_owned();
    let path = Path::new(path);
    let directory = directory.unwrap_or_else(|| mixed_directory(path, w, cx));
    let name = path.file_name().and_then(|s| s.to_str()).unwrap_or(&full);
    let name = ui::one_line_text(name.to_owned());
    let (glyph, suffix) = classify(&name, directory);
    let muted = cx.theme().muted_foreground;
    let mut text = StyledText::new(name.clone());
    if let Some(range) = suffix {
        text = text.with_highlights([(range, muted.into())]);
    }
    h_flex()
        .id(id)
        .test_support()
        .role(Role::Label)
        .aria_label(name)
        .min_w_0()
        .flex_1()
        .gap(px(7.))
        .child(icon(glyph).size(px(15.)).text_color(muted))
        .child(
            div()
                .min_w_0()
                .flex_1()
                .truncate()
                .text_ellipsis_middle()
                .text_size(px(13.))
                .text_color(cx.theme().foreground.opacity(0.94))
                .child(text),
        )
        .tooltip(move |w, cx| {
            component::tooltip::Tooltip::new(full.clone())
                .max_w(px(480.))
                .build(w, cx)
        })
}

#[cfg(test)]
mod tests {
    use super::{Glyph, classify};

    #[test]
    fn file_type_uses_only_the_final_extension_and_keeps_its_spelling() {
        for (name, glyph, suffix) in [
            ("第一集.eng.SUP", Glyph::Captions, ".SUP"),
            ("S01E01.idx", Glyph::Captions, ".idx"),
            ("S01E01.sub", Glyph::Captions, ".sub"),
            ("film.MkV", Glyph::Film, ".MkV"),
            ("sound.flac", Glyph::Music, ".flac"),
            ("poster.png", Glyph::Image, ".png"),
            ("note.pdf", Glyph::FileText, ".pdf"),
            ("sheet.csv", Glyph::FileSpreadsheet, ".csv"),
            ("files.tar.gz", Glyph::FileArchive, ".gz"),
            ("file.未知", Glyph::File, ".未知"),
        ] {
            let (icon, range) = classify(name, false);
            assert_eq!(icon, glyph);
            assert_eq!(&name[range.unwrap()], suffix);
        }
    }

    #[test]
    fn folders_and_extensionless_files_keep_a_uniform_label() {
        assert_eq!(classify("Extras.2026.mp4", true), (Glyph::Folder, None));
        for name in ["README", ".env", "name."] {
            assert_eq!(classify(name, false), (Glyph::File, None));
        }
    }
}
