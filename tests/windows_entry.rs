//! Windows chooses whether to create a console before the Rust entry point runs.
#![cfg(windows)]

use std::{
    fs::File,
    io::{Read, Seek, SeekFrom},
};

#[test]
fn executable_uses_the_expected_windows_subsystem() -> std::io::Result<()> {
    let mut exe = File::open(env!("CARGO_BIN_EXE_mocubie"))?;
    let mut offset = [0; 4];
    exe.seek(SeekFrom::Start(0x3c))?;
    exe.read_exact(&mut offset)?;
    // PE signature, COFF header, then the Subsystem field in the optional header.
    let pe = u32::from_le_bytes(offset);
    exe.seek(SeekFrom::Start(u64::from(pe) + 4 + 20 + 68))?;
    let mut subsystem = [0; 2];
    exe.read_exact(&mut subsystem)?;
    const WINDOWS_GUI: u16 = 2;
    const WINDOWS_CUI: u16 = 3;
    let expected = if cfg!(feature = "desktop") {
        WINDOWS_GUI
    } else {
        WINDOWS_CUI
    };
    assert_eq!(u16::from_le_bytes(subsystem), expected);
    Ok(())
}

#[cfg(feature = "desktop")]
#[test]
fn gpui_can_load_the_desktop_icon() {
    use windows_sys::Win32::{
        Foundation::FreeLibrary,
        System::LibraryLoader::{
            LOAD_LIBRARY_AS_DATAFILE, LOAD_LIBRARY_AS_IMAGE_RESOURCE, LoadLibraryExW,
        },
        UI::WindowsAndMessaging::{DestroyIcon, IMAGE_ICON, LR_DEFAULTSIZE, LoadImageW},
    };

    let path: Vec<u16> = env!("CARGO_BIN_EXE_mocubie")
        .encode_utf16()
        .chain([0])
        .collect();
    // SAFETY: The path is NUL-terminated. Map resources without executing the
    // binary and release both handles. GPUI requests group 1 at the system size.
    unsafe {
        let module = LoadLibraryExW(
            path.as_ptr(),
            std::ptr::null_mut(),
            LOAD_LIBRARY_AS_DATAFILE | LOAD_LIBRARY_AS_IMAGE_RESOURCE,
        );
        assert!(!module.is_null(), "{}", std::io::Error::last_os_error());
        let icon = LoadImageW(module, 1 as _, IMAGE_ICON, 0, 0, LR_DEFAULTSIZE);
        let error = std::io::Error::last_os_error();
        FreeLibrary(module);
        assert!(!icon.is_null(), "Missing desktop icon resource 1: {error}");
        DestroyIcon(icon);
    }
}
