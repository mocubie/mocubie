use mocubie_core::{Store, pack};
use std::{
    fs::{self, File},
    io::Write,
    path::{Path, PathBuf},
};
use uuid::Uuid;
use zip::{ZipWriter, write::SimpleFileOptions};

struct Fixture(PathBuf);
impl Fixture {
    fn new() -> Self {
        let path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../target")
            .join(Uuid::new_v4().to_string());
        fs::create_dir_all(&path).unwrap();
        Self(dunce::canonicalize(path).unwrap())
    }
    fn store(&self) -> Store {
        Store::new(self.0.join("home")).unwrap()
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn reject_unsafe_members_and_keep_staging_empty() {
    let f = Fixture::new();
    let store = f.store();
    let path = f.0.join("bad.zip");
    for name in [
        "../escape",
        "/absolute",
        "drive:c",
        "a\\b",
        "AUX.txt",
        "node_modules/code",
        "foo/bar.",
    ] {
        let mut z = ZipWriter::new(File::create(&path).unwrap());
        z.start_file(name, SimpleFileOptions::default()).unwrap();
        z.write_all(b"invalid").unwrap();
        z.finish().unwrap();
        let err = store.install(&path).unwrap_err();
        assert!(err.to_string().contains("Unsafe"), "{name}: {err}");
        assert!(store.list().unwrap().is_empty());
        assert_eq!(
            fs::read_dir(store.packages.join(".staging"))
                .unwrap()
                .count(),
            0
        );
    }
}

#[test]
fn invalid_manifest_never_registers_an_archive_or_development_folder() {
    let f = Fixture::new();
    let store = f.store();
    let source = f.0.join("source");
    fs::create_dir(&source).unwrap();
    let invalid = r#"
manifest: 1
hostApi: "^0.1.0"
id: dev.example.invalid
version: "1.0.0"
name: {en: Invalid}
runtime: { type: nodejs, version: ">=22" }
apps:
  process: { name: Process, entry: process.mjs }
"#;
    let path = f.0.join("invalid.zip");
    let mut zip = ZipWriter::new(File::create(&path).unwrap());
    for (name, content) in [("manifest.yaml", invalid), ("process.mjs", "")] {
        fs::write(source.join(name), content).unwrap();
        zip.start_file(name, SimpleFileOptions::default()).unwrap();
        zip.write_all(content.as_bytes()).unwrap();
    }
    drop(zip.finish().unwrap());
    for err in [
        store.inspect_checked(&path).unwrap_err(),
        store.import_checked(&path, &[], "").unwrap_err(),
        store.open_development(&source).unwrap_err(),
    ] {
        assert!(err.is::<mocubie_core::manifest::InvalidMetadata>());
        assert!(format!("{err:#}").contains("/name"), "{err:#}");
    }
    assert!(store.active_development().unwrap().is_empty());
    assert!(store.imported_packages().unwrap().is_empty());
    assert!(store.list().unwrap().is_empty());
    assert!(!store.packages.join("dev.example.invalid").exists());
}

#[test]
fn failed_preparation_is_never_registered() {
    let f = Fixture::new();
    let store = f.store();
    let source = f.0.join("source");
    fs::create_dir(&source).unwrap();
    fs::write(
        source.join("manifest.yaml"),
        r#"
manifest: 1
hostApi: "^0.1.0"
id: dev.example.unready
version: "1.0.0"
name: Unready
runtime: { type: nodejs, version: ">=22" }
apps:
  process: { name: Process, entry: process.mjs }
"#,
    )
    .unwrap();
    fs::write(source.join("process.mjs"), "throw Error('must not run')").unwrap();
    let info = pack(&source, &source).unwrap();
    let path = Path::new(info["path"].as_str().unwrap());
    assert_eq!(store.inspect(path).unwrap()["id"], "dev.example.unready");
    store
        .set_preference("nodePath", serde_json::json!(f.0.join("absent")))
        .unwrap();
    assert!(store.install(path).is_err());
    assert!(store.list().unwrap().is_empty());
    assert!(
        !store
            .packages
            .join("dev.example.unready/current.json")
            .exists()
    );
    assert!(!store.data.exists());
    assert_eq!(pack(&source, &source).unwrap()["sha256"], info["sha256"]);
}
