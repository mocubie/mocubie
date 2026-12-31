//! Windows shell filters need IFileDialog::SetFileTypes, which the generic
//! GPUI path prompt does not expose. Each dialog owns a short-lived STA.
use super::{Filter, Paths, Value, Window};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use smol::channel::{Receiver, Sender};
use std::{cell::RefCell, path::PathBuf};
use windows::{
    Win32::{
        Foundation::{ERROR_CANCELLED, HWND},
        System::Com::{
            CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx,
            CoTaskMemFree, CoUninitialize,
        },
        UI::{
            Shell::{
                Common::COMDLG_FILTERSPEC, FOS_ALLOWMULTISELECT, FOS_FILEMUSTEXIST,
                FOS_FORCEFILESYSTEM, FOS_NOCHANGEDIR, FOS_NOTESTFILECREATE, FOS_PATHMUSTEXIST,
                FileOpenDialog, FileSaveDialog, IFileDialog, IFileOpenDialog, IShellItem,
                SIGDN_FILESYSPATH,
            },
            WindowsAndMessaging::{GetWindowThreadProcessId, KillTimer, SetTimer},
        },
    },
    core::{HRESULT, HSTRING, Interface, PCWSTR},
};

pub(super) fn prompt(
    window: &Window,
    spec: &Value,
    save: bool,
    multiple: bool,
) -> anyhow::Result<Receiver<Paths>> {
    let RawWindowHandle::Win32(handle) = HasWindowHandle::window_handle(window)?.as_raw() else {
        anyhow::bail!("Missing native window handle");
    };
    let owner = handle.hwnd;
    let groups = Filter::groups(spec)?;
    let (sender, receiver) = smol::channel::bounded(1);
    // Shell dialogs can synchronously message the owning window. Keep GPUI's
    // foreground thread free to dispatch those messages while awaiting a reply.
    std::thread::Builder::new()
        .name("mocubie-file-picker".into())
        .spawn(move || {
            let result = show(HWND(owner.get() as _), &groups, save, multiple, &sender);
            let _ = sender.try_send(result);
        })?;
    Ok(receiver)
}

struct Apartment;

impl Apartment {
    fn enter() -> windows::core::Result<Self> {
        unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok()? };
        Ok(Self)
    }
}

impl Drop for Apartment {
    fn drop(&mut self) {
        unsafe { CoUninitialize() };
    }
}

struct FileDialog {
    native: IFileDialog,
    _strings: Vec<(HSTRING, HSTRING)>,
}

impl FileDialog {
    fn new(groups: &[Filter], save: bool, multiple: bool) -> windows::core::Result<Self> {
        let class = if save { FileSaveDialog } else { FileOpenDialog };
        let dialog: IFileDialog = unsafe { CoCreateInstance(&class, None, CLSCTX_INPROC_SERVER)? };
        let mut flags = unsafe { dialog.GetOptions()? }
            | FOS_FORCEFILESYSTEM
            | FOS_PATHMUSTEXIST
            | FOS_NOCHANGEDIR;
        if save {
            flags |= FOS_NOTESTFILECREATE;
        } else {
            flags |= FOS_FILEMUSTEXIST;
            if multiple {
                flags |= FOS_ALLOWMULTISELECT;
            }
        }
        // Keep both buffers for every pair alive through Show and GetResult.
        let strings = groups
            .iter()
            .map(|g| (HSTRING::from(&g.name), HSTRING::from(&g.pattern)))
            .collect::<Vec<_>>();
        let filters = strings
            .iter()
            .map(|(name, pattern)| COMDLG_FILTERSPEC {
                pszName: PCWSTR(name.as_ptr()),
                pszSpec: PCWSTR(pattern.as_ptr()),
            })
            .collect::<Vec<_>>();
        unsafe {
            dialog.SetOptions(flags)?;
            dialog.SetFileTypes(&filters)?;
            dialog.SetFileTypeIndex(1)?;
        }
        Ok(Self {
            native: dialog,
            _strings: strings,
        })
    }
}

fn show(
    owner: HWND,
    groups: &[Filter],
    save: bool,
    multiple: bool,
    reply: &Sender<Paths>,
) -> Paths {
    let _apartment = Apartment::enter()?;
    let configured = FileDialog::new(groups, save, multiple)?;
    let dialog = &configured.native;
    if cancelled(owner, reply) {
        return Ok(None);
    }
    let _watch = Watch::start(owner, reply, dialog)?;
    if let Err(error) = unsafe { dialog.Show(Some(owner)) } {
        if error.code() == HRESULT::from_win32(ERROR_CANCELLED.0) {
            return Ok(None);
        }
        return Err(error.into());
    }
    if save {
        // A fixed default extension would ignore changes to the active group.
        let selected = unsafe { dialog.GetFileTypeIndex()? };
        let result = path_of(unsafe { dialog.GetResult()? })?;
        Ok(Some(vec![Filter::complete(groups, selected, result)?]))
    } else {
        let results = unsafe { dialog.cast::<IFileOpenDialog>()?.GetResults()? };
        let count = unsafe { results.GetCount()? };
        let mut paths = Vec::with_capacity(count as usize);
        for i in 0..count {
            paths.push(path_of(unsafe { results.GetItemAt(i)? })?);
        }
        Ok(Some(paths))
    }
}

fn path_of(item: IShellItem) -> windows::core::Result<PathBuf> {
    let name = unsafe { item.GetDisplayName(SIGDN_FILESYSPATH)? };
    let path = unsafe { name.to_string() };
    unsafe { CoTaskMemFree(Some(name.0.cast())) };
    Ok(PathBuf::from(path?))
}

fn cancelled(owner: HWND, reply: &Sender<Paths>) -> bool {
    let mut pid = 0;
    unsafe { GetWindowThreadProcessId(owner, Some(&mut pid)) };
    reply.is_closed() || pid != std::process::id()
}

// Cancellation must run on the STA that owns IFileDialog. A thread timer
// works inside the shell's modal loop, even when the user is idle.
thread_local! {
    static ACTIVE: RefCell<Option<(HWND, Sender<Paths>, IFileDialog)>> = const { RefCell::new(None) };
}

struct Watch(usize);

impl Watch {
    fn start(
        owner: HWND,
        reply: &Sender<Paths>,
        dialog: &IFileDialog,
    ) -> windows::core::Result<Self> {
        let id = unsafe { SetTimer(None, 0, 150, Some(check_owner)) };
        if id == 0 {
            return Err(windows::core::Error::from_thread());
        }
        ACTIVE.with(|slot| slot.replace(Some((owner, reply.clone(), dialog.clone()))));
        Ok(Self(id))
    }
}

impl Drop for Watch {
    fn drop(&mut self) {
        unsafe {
            let _ = KillTimer(None, self.0);
        }
        ACTIVE.with(|slot| slot.take());
    }
}

unsafe extern "system" fn check_owner(_: HWND, _: u32, _: usize, _: u32) {
    let dialog = ACTIVE.with(|slot| {
        let mut slot = slot.borrow_mut();
        if slot
            .as_ref()
            .is_some_and(|(owner, reply, _)| cancelled(*owner, reply))
        {
            return slot.take().map(|(_, _, dialog)| dialog);
        }
        None
    });
    if let Some(dialog) = dialog {
        let _ = unsafe { dialog.Close(HRESULT::from_win32(ERROR_CANCELLED.0)) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn shell_dialog_accepts_ordered_groups_for_open_and_save() -> anyhow::Result<()> {
        let _apartment = Apartment::enter()?;
        let groups = Filter::groups(&json!({"filters":[
            {"name":"Média","extensions":["mkv","mp4","wav"]},
            {"name":"Audio","extensions":["wav"]}
        ]}))?;
        for save in [false, true] {
            let dialog = FileDialog::new(&groups, save, !save)?;
            let native = &dialog.native;
            unsafe {
                let flags = native.GetOptions()?;
                assert_eq!(flags.contains(FOS_ALLOWMULTISELECT), !save);
                assert_eq!(native.GetFileTypeIndex()?, 1);
                native.SetFileTypeIndex(2)?;
                assert_eq!(native.GetFileTypeIndex()?, 2);
            }
        }
        Ok(())
    }
}
