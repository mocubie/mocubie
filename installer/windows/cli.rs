//! The console subsystem makes Windows shells wait for CLI output and status.
//! The adjacent desktop host handles every command, including open and dev.
use std::{env, io, process};

fn run() -> io::Result<i32> {
    let exe = env::current_exe()?;
    let host = exe
        .parent()
        .and_then(|bin| bin.parent())
        .ok_or_else(|| io::Error::other("Missing installation directory"))?
        .join("mocubie.exe");
    let mut child = process::Command::new(host)
        .args(env::args_os().skip(1))
        .spawn()?;

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn SetConsoleCtrlHandler(handler: *const (), add: i32) -> i32;
    }
    // SAFETY: the null handler suppresses Ctrl+C only for this process. Set it
    // after spawning so the child can still cancel work and report its status.
    unsafe { SetConsoleCtrlHandler(std::ptr::null(), 1) };
    Ok(child.wait()?.code().unwrap_or(1))
}

fn main() {
    process::exit(run().unwrap_or_else(|error| {
        eprintln!("Cannot run Mocubie: {error}");
        1
    }));
}
