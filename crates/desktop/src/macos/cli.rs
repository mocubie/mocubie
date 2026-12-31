//! The system command is a link to the installed app, never to a mounted DMG.
use super::*;
use std::{fs, io, os::unix::fs::symlink, process::Command};

const EXECUTABLE: &str = "/Applications/Mocubie.app/Contents/MacOS/mocubie";
const LINK: &str = "/usr/local/bin/mocubie";
const CONFLICT: &str =
    "Another file or link already uses /usr/local/bin/mocubie. It was left unchanged.";
const INSTALLED: &str =
    "Open a new terminal and run mocubie --version. Your shell needs /usr/local/bin in PATH.";
const MISSING: &str = "There is no mocubie command in /usr/local/bin.";
const MOVE_APP: &str =
    "Move Mocubie.app to Applications, then open it there to install the command.";

#[derive(Clone, Copy, PartialEq)]
pub(super) enum Change {
    Install,
    Remove,
}

struct Link {
    path: PathBuf,
    target: PathBuf,
}

impl Link {
    fn current(change: Change) -> io::Result<Self> {
        // The isolated driver can only touch its own disposable profile.
        if cfg!(feature = "gui-test") {
            let home = std::env::var_os("MOCUBIE_HOME").ok_or(io::ErrorKind::NotFound)?;
            return Ok(Self {
                path: PathBuf::from(home).join("test-bin/mocubie"),
                target: std::env::current_exe()?,
            });
        }
        if change == Change::Install
            && fs::canonicalize(std::env::current_exe()?)? != Path::new(EXECUTABLE)
        {
            return Err(io::Error::other(t(MOVE_APP).to_owned()));
        }
        Ok(Self {
            path: LINK.into(),
            target: EXECUTABLE.into(),
        })
    }

    fn installed(&self) -> io::Result<bool> {
        // Never follow an existing link, including a dangling one.
        for parent in self.path.ancestors().skip(1).take(2) {
            match fs::symlink_metadata(parent) {
                Ok(meta) if !meta.is_dir() => return Err(io::Error::other(t(CONFLICT).to_owned())),
                Ok(_) => (),
                Err(e) if e.kind() == io::ErrorKind::NotFound => (),
                Err(e) => return Err(e),
            }
        }
        match fs::symlink_metadata(&self.path) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(false),
            Err(e) => Err(e),
            Ok(meta)
                if meta.is_symlink()
                    && fs::read_link(&self.path)?.as_os_str() == self.target.as_os_str() =>
            {
                Ok(true)
            }
            Ok(_) => Err(io::Error::other(t(CONFLICT).to_owned())),
        }
    }

    fn change(&self, change: Change) -> io::Result<()> {
        // Recheck after the confirmation dialog. symlink never replaces an entry.
        if self.installed()? == (change == Change::Install) {
            return Ok(());
        }
        match change {
            Change::Install => {
                if !fs::symlink_metadata(&self.target)?.is_file() {
                    return Err(io::Error::other(t(MOVE_APP).to_owned()));
                }
                fs::create_dir_all(self.path.parent().unwrap())?;
                symlink(&self.target, &self.path)
            }
            Change::Remove => fs::remove_file(&self.path),
        }
    }

    fn apply(&self, change: Change) -> io::Result<bool> {
        match self.change(change) {
            Ok(()) => Ok(true),
            Err(e)
                if e.kind() == io::ErrorKind::PermissionDenied
                    && !cfg!(any(test, feature = "gui-test"))
                    && self.path == Path::new(LINK)
                    && self.target == Path::new(EXECUTABLE) =>
            {
                if !authorize(change)? {
                    return Ok(false);
                }
                if self.installed()? != (change == Change::Install) {
                    return Err(io::Error::other(
                        t("The command link did not change.").to_owned(),
                    ));
                }
                Ok(true)
            }
            Err(e) => Err(e),
        }
    }
}

// Only these fixed operations can request elevation. No path, package data or
// user-provided command is interpolated into the privileged shell.
fn authorize(change: Change) -> io::Result<bool> {
    let (action, prompt) = match change {
        Change::Install => (
            "action=install\n",
            "Mocubie needs permission to create /usr/local/bin/mocubie.",
        ),
        Change::Remove => (
            "action=remove\n",
            "Mocubie needs permission to remove /usr/local/bin/mocubie.",
        ),
    };
    let script = r#"on run argv
        try
            do shell script (item 1 of argv) with prompt (item 2 of argv) with administrator privileges
            return "done"
        on error number -128
            return "cancelled"
        end try
    end run"#;
    let result = Command::new("/usr/bin/osascript")
        .args(["-e", script])
        .arg(format!("{action}{}", include_str!("cli_admin.sh")))
        .arg(t(prompt))
        .output()?;
    match (result.status.success(), result.stdout.trim_ascii()) {
        (true, b"done") => Ok(true),
        (true, b"cancelled") => Ok(false),
        _ => Err(io::Error::other(
            t("Check administrator access and the permissions of /usr/local/bin.").to_owned(),
        )),
    }
}

pub(super) fn available(cx: &App) -> bool {
    let desktop = cx.global::<Desktop>();
    !desktop.cli_pending && !desktop.maintenance && !desktop.quitting
}

fn notice(w: &mut Window, cx: &mut App, title: &str, detail: &str) {
    drop(dialog::prompt(t(title), detail).ask(w, cx, t("Close"), &[]));
}

pub(super) fn request(change: Change, w: &mut Window, cx: &mut App) {
    if !available(cx) || w.has_active_dialog(cx) {
        return;
    }
    let install = change == Change::Install;
    let failure = if install {
        "Could not install the command"
    } else {
        "Could not remove the command"
    };
    let link = match Link::current(change).and_then(|link| Ok((link.installed()?, link))) {
        Ok((true, _)) if install => {
            return notice(w, cx, "Command already installed", t(INSTALLED));
        }
        Ok((false, _)) if !install => return notice(w, cx, "Command not installed", t(MISSING)),
        Ok((_, link)) => link,
        Err(e) => return notice(w, cx, failure, &e.to_string()),
    };
    let (title, detail, button, variant) = if install {
        (
            "Install the mocubie command?",
            "Link /usr/local/bin/mocubie to the CLI in /Applications/Mocubie.app for all users. macOS may ask for administrator approval.",
            "Install command",
            dialog::Primary,
        )
    } else {
        (
            "Remove the mocubie command?",
            "Remove only the link at /usr/local/bin/mocubie for all users. The app and its data will stay in place. macOS may ask for administrator approval.",
            "Remove command",
            dialog::Danger,
        )
    };
    let answer = dialog::prompt(t(title), t(detail)).confirm(w, cx, t(button), variant);
    let owner = w.window_handle();
    cx.global_mut::<Desktop>().cli_pending = true;
    cx.refresh_windows();
    cx.spawn(async move |cx| {
        if answer.await {
            let result = smol::unblock(move || link.apply(change)).await;
            let _ = owner.update(cx, |_, w, cx| match result {
                Ok(false) => (),
                Ok(true) if install => notice(w, cx, "Command installed", t(INSTALLED)),
                Ok(true) => notice(
                    w,
                    cx,
                    "Command removed",
                    t("Removed /usr/local/bin/mocubie."),
                ),
                Err(e) => notice(w, cx, failure, &e.to_string()),
            });
        }
        cx.update(|cx| {
            cx.global_mut::<Desktop>().cli_pending = false;
            cx.refresh_windows();
            quit_if_idle(cx);
        });
    })
    .detach();
}

#[cfg(test)]
mod tests {
    use super::{Change, Link, Path, fs, symlink};

    fn with_link(check: impl FnOnce(&Link)) {
        let root = std::env::temp_dir().join(uuid::Uuid::new_v4().to_string());
        let link = Link {
            path: root.join("local/bin/mocubie"),
            target: root.join("测试 App/Contents/MacOS/mocubie"),
        };
        fs::create_dir_all(link.target.parent().unwrap()).unwrap();
        fs::write(&link.target, "app").unwrap();
        check(&link);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn install_and_remove_are_repeatable_and_preserve_the_app() {
        with_link(|link| {
            assert!(!link.installed().unwrap());
            for _ in 0..2 {
                link.apply(Change::Install).unwrap();
                assert_eq!(fs::read_link(&link.path).unwrap(), link.target);
            }
            for _ in 0..2 {
                link.apply(Change::Remove).unwrap();
                assert!(!link.installed().unwrap());
            }
            assert_eq!(fs::read(&link.target).unwrap(), b"app");
        });
    }

    #[test]
    fn only_the_exact_link_can_be_removed_after_moving_the_app() {
        with_link(|link| {
            link.change(Change::Install).unwrap();
            fs::remove_file(&link.target).unwrap();
            assert!(link.installed().unwrap());
            link.change(Change::Remove).unwrap();
            assert!(!link.path.is_symlink());
            assert!(link.change(Change::Install).is_err());
        });
    }

    #[test]
    fn preserve_conflicts_even_if_they_appear_after_confirmation() {
        with_link(|link| {
            let reject = || {
                for change in [Change::Install, Change::Remove] {
                    assert!(link.apply(change).is_err());
                }
            };
            fs::create_dir_all(link.path.parent().unwrap()).unwrap();
            fs::write(&link.path, "other").unwrap();
            reject();
            assert_eq!(fs::read(&link.path).unwrap(), b"other");
            fs::remove_file(&link.path).unwrap();
            symlink("missing", &link.path).unwrap();
            reject();
            assert_eq!(fs::read_link(&link.path).unwrap(), Path::new("missing"));
            fs::remove_file(&link.path).unwrap();
            fs::create_dir(&link.path).unwrap();
            reject();
            assert!(link.path.is_dir());
        });
    }

    #[test]
    fn refuse_redirected_bin_directory() {
        with_link(|link| {
            let bin = link.path.parent().unwrap();
            fs::create_dir_all(bin.parent().unwrap()).unwrap();
            symlink(link.target.parent().unwrap(), bin).unwrap();
            assert!(link.change(Change::Install).is_err());
            assert!(link.change(Change::Remove).is_err());
            assert!(link.target.is_file());
        });
    }
}
