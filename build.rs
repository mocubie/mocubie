fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    #[cfg(feature = "desktop")]
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        windows_desktop();
    }
}

#[cfg(feature = "desktop")]
fn windows_desktop() {
    // GPUI loads icon group 1 from the running executable for every window.
    println!("cargo:rerun-if-changed=installer/windows/Mocubie.rc");
    println!("cargo:rerun-if-changed=installer/windows/Mocubie.ico");
    let tuple = concat!(
        env!("CARGO_PKG_VERSION_MAJOR"),
        ",",
        env!("CARGO_PKG_VERSION_MINOR"),
        ",",
        env!("CARGO_PKG_VERSION_PATCH"),
        ",0"
    );
    let resource = include_str!("installer/windows/Mocubie.rc")
        .replace("@VERSION@", env!("CARGO_PKG_VERSION"))
        .replace("@VERSION_TUPLE@", tuple);
    let rc = std::path::PathBuf::from(std::env::var_os("OUT_DIR").unwrap()).join("Mocubie.rc");
    std::fs::write(&rc, resource).expect("write desktop resource script");
    embed_resource::compile_for(
        rc,
        ["mocubie"],
        embed_resource::ParamsIncludeDirs(["installer/windows"]),
    )
    .manifest_required()
    .expect("compile the Windows desktop icon and version information");

    // GPUI renders nested form elements on the window thread. Unoptimized
    // builds can exhaust the default Windows main stack on a settings page.
    if std::env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("msvc") {
        println!("cargo::rustc-link-arg-bin=mocubie=/STACK:8388608");
    }
}
