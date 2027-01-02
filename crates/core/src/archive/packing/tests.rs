use super::*;
use crate::{Scratch, archive::extract, pack, pack_preview};
use std::collections::BTreeSet;
use zip::ZipArchive;

fn put(root: &Path, name: &str, contents: &str) -> Result<()> {
    let file = root.join(name);
    fs::create_dir_all(file.parent().unwrap())?;
    fs::write(file, contents)?;
    Ok(())
}

fn fixture() -> Result<Scratch> {
    let root = Scratch::new(&Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target"))?;
    put(
        &root.0,
        "manifest.yaml",
        r#"
manifest: 1
id: org.example.packing
hostApi: "^0.1.0"
version: "1.0.0"
name: Archive
runtime: { type: python, version: ">=3.10" }
defaultLocale: en
locales: { fr: locales/fr.yaml }
apps:
  run: { source: app.yaml }
"#,
    )?;
    put(
        &root.0,
        "app.yaml",
        r#"
name: Test
entry: main.py
params:
  mode: { type: string, options: { source: data/options.json } }
"#,
    )?;
    put(
        &root.0,
        "data/options.json",
        r#"[{"id":"run","value":"run"}]"#,
    )?;
    put(&root.0, "locales/fr.yaml", "name: Paquet")?;
    put(&root.0, "main.py", "def main(ctx): pass")?;
    Ok(root)
}

fn names(plan: &Value, key: &str) -> BTreeSet<String> {
    plan[key]
        .as_array()
        .unwrap()
        .iter()
        .map(|item| item["path"].as_str().unwrap().to_owned())
        .collect()
}

#[test]
fn preview_is_read_only_and_matches_exported_files_and_sizes() -> Result<()> {
    let base = fixture()?;
    let root = base.0.as_path();
    for name in [
        "docs/guide.md",
        "docs/extra.md",
        "nested/excluded.log",
        "nested/test.TMP",
        "nested/keep.tmp",
        "other/keep.tmp",
        "ignored/nested/example.data",
        "foo",
        "sub/foo",
        "dist/entry.mjs",
        "nested/dist/entry.mjs",
        "target/export/run.py",
        "target/cache.dat",
        "archive.DAT",
        "org.example.packing-0.4.0.zip",
        "normal.zip",
    ] {
        put(root, name, "test")?;
    }
    put(root, ".gitignore", "archive.DAT\n")?;
    put(
        root,
        IGNORE_FILE,
        "\u{feff}# package only\r\n*.tmp\r\n!nested/keep.tmp\r\n*.log\r\ndocs/\r\n!docs/guide.md\r\nignored/**/*.data\r\n/foo\r\n!/dist/\r\n!target/export/run.py\r\n",
    )?;
    let plan = pack_preview(root, root)?;
    let path = Path::new(string(&plan["path"])?);
    assert!(!path.exists());
    let included = names(&plan, "included");
    let excluded = names(&plan, "excluded");
    for name in [
        "docs/guide.md",
        "nested/keep.tmp",
        "sub/foo",
        "dist/entry.mjs",
        "target/export/run.py",
        "archive.DAT",
        "normal.zip",
    ] {
        assert!(included.contains(name), "{name}: {plan}");
    }
    for name in [
        IGNORE_FILE,
        "docs/extra.md",
        "nested/excluded.log",
        "nested/test.TMP",
        "other/keep.tmp",
        "ignored/nested/example.data",
        "foo",
        "nested/dist/entry.mjs",
        "target/cache.dat",
        "org.example.packing-0.4.0.zip",
    ] {
        assert!(excluded.contains(name), "{name}: {plan}");
    }
    assert!(
        plan["excluded"]
            .as_array()
            .unwrap()
            .iter()
            .all(|e| !e["reason"].as_str().unwrap().is_empty())
    );
    let packed = pack(root, root)?;
    assert_eq!(packed["path"], plan["path"]);
    let mut archive = ZipArchive::new(File::open(path)?)?;
    assert_eq!(
        archive
            .file_names()
            .map(String::from)
            .collect::<BTreeSet<_>>(),
        included
    );
    let mut total = 0;
    for f in plan["included"].as_array().unwrap() {
        let size = archive.by_name(string(&f["path"])?)?.size();
        assert_eq!(f["size"], size);
        total += size;
    }
    assert_eq!(plan["size"], total);
    assert_eq!(pack_preview(root, root)?["included"], plan["included"]);
    Ok(())
}

#[test]
fn system_exclusions_cannot_be_overridden_and_import_rejects_them() -> Result<()> {
    let base = fixture()?;
    let root = base.0.as_path();
    put(root, IGNORE_FILE, "!**/*\n")?;
    for name in [
        "nested/.EnV.local",
        "nested/.DS_Store",
        "nested/._file.txt",
        "__MACOSX/._main.py",
        "a/.git/config",
        "node_modules/npm/cli.js",
        "a/.vEnV/run",
        "nested/code.pyc",
        "a/.mocubieignore",
    ] {
        put(root, name, "must not ship")?;
    }
    let plan = pack_preview(root, root)?;
    let excluded = names(&plan, "excluded");
    for name in [
        IGNORE_FILE,
        "nested/.EnV.local",
        "nested/.DS_Store",
        "nested/._file.txt",
        "__MACOSX/",
        "a/.git/",
        "node_modules/",
        "a/.vEnV/",
        "nested/code.pyc",
        "a/.mocubieignore",
    ] {
        assert!(excluded.contains(name), "{name}: {plan}");
    }
    assert_eq!(names(&plan, "included").len(), 5);
    let archive = root.join("invalid.zip");
    let mut writer = ZipWriter::new(File::create_new(&archive)?);
    writer.start_file("nested/.ENV.token", SimpleFileOptions::default())?;
    writer.finish()?;
    let target = Scratch::new(root)?;
    assert!(extract(&archive, &target.0).is_err());
    assert!(!target.0.join("nested").exists());
    Ok(())
}

#[test]
fn finder_metadata_in_existing_archives_is_not_extracted() -> Result<()> {
    let base = fixture()?;
    let archive = base.0.join("existing.zip");
    let mut writer = ZipWriter::new(File::create_new(&archive)?);
    for name in [
        "__MACOSX/._main.py",
        ".DS_Store",
        "data/._file.txt",
        "main.py",
    ] {
        writer.start_file(name, SimpleFileOptions::default())?;
    }
    writer.finish()?;
    let target = Scratch::new(&base.0)?;
    let files = extract(&archive, &target.0)?;
    assert_eq!(files.len(), 1);
    assert_eq!(files[0]["path"], "main.py");
    assert_eq!(fs::read_dir(&target.0)?.count(), 1);
    Ok(())
}

#[test]
fn invalid_rules_and_missing_resources_do_not_publish_an_archive() -> Result<()> {
    let base = fixture()?;
    let root = base.0.as_path();
    put(
        root,
        "locales/fr.yaml",
        "name: Paquet\napps: {run: {source: locales/fr/run.yaml}}",
    )?;
    put(root, "locales/fr/run.yaml", "name: Tester")?;
    put(
        root,
        "requirements.txt",
        "# Required on the Python convention",
    )?;
    let previous = root.join("org.example.packing-1.0.0.zip");
    fs::write(&previous, b"original")?;
    for item in [
        "manifest.yaml",
        "app.yaml",
        "data/options.json",
        "locales/fr.yaml",
        "locales/fr/run.yaml",
        "main.py",
        "requirements.txt",
        "[invalid",
    ] {
        put(root, IGNORE_FILE, item)?;
        for error in [
            pack_preview(root, root).unwrap_err(),
            pack(root, root).unwrap_err(),
        ] {
            let message = format!("{error:#}").replace('\\', "/");
            assert!(message.contains(IGNORE_FILE), "{message}");
            if !item.starts_with('[') {
                assert!(message.contains(item), "{message}");
            }
        }
        assert_eq!(fs::read(&previous)?, b"original");
    }
    Ok(())
}

#[test]
fn optional_groups_keep_nested_requirements_and_constraints() -> Result<()> {
    let base = fixture()?;
    let root = base.0.as_path();
    let manifest = fs::read_to_string(root.join("manifest.yaml"))?;
    put(
        root,
        "manifest.yaml",
        &format!("{manifest}\ndependencies:\n  extra: {{file: deps.txt, optional: true}}\n"),
    )?;
    put(root, "deps.txt", "-r dependencies/extra.txt")?;
    put(root, "dependencies/extra.txt", "--constraint limits.txt")?;
    let missing = pack_preview(root, root).unwrap_err();
    assert!(format!("{missing:#}").contains("limits.txt"));
    put(
        root,
        "dependencies/limits.txt",
        "# Package-local constraints",
    )?;
    put(root, IGNORE_FILE, "limits.txt")?;
    assert!(
        pack_preview(root, root)
            .unwrap_err()
            .to_string()
            .contains("limits.txt")
    );
    assert!(
        pack(root, root)
            .unwrap_err()
            .to_string()
            .contains("limits.txt")
    );
    put(root, IGNORE_FILE, "*.txt\n!deps.txt\n!dependencies/*.txt\n")?;
    pack(root, root)?;
    Ok(())
}

#[test]
fn build_directories_are_optional_unless_referenced() -> Result<()> {
    let base = fixture()?;
    let root = base.0.as_path();
    put(root, "dist/main.py", "")?;
    put(root, "target/object", "")?;
    let excluded = names(&pack_preview(root, root)?, "excluded");
    assert!(excluded.contains("dist/") && excluded.contains("target/"));
    put(root, "app.yaml", "name: Test\nentry: dist/main.py\n")?;
    assert!(pack_preview(root, root).is_err());
    put(root, IGNORE_FILE, "!dist/main.py\n")?;
    pack(root, root)?;
    Ok(())
}

#[test]
#[cfg(unix)]
fn linked_rules_and_payloads_are_rejected() -> Result<()> {
    let base = fixture()?;
    let root = base.0.as_path();
    std::os::unix::fs::symlink(root.join("main.py"), root.join("linked.py"))?;
    assert!(pack_preview(root, root).is_err());
    std::os::unix::fs::symlink(root.join("app.yaml"), root.join(IGNORE_FILE))?;
    assert!(
        pack_preview(root, root)
            .unwrap_err()
            .to_string()
            .contains(IGNORE_FILE)
    );
    Ok(())
}
