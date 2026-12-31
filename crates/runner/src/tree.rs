//! Each invocation owns a separate process group or job. The host blocks on
//! stdin until the parent has assigned it to that group.

use anyhow::Result;
use std::process::{Child, Command, Stdio};

pub(crate) struct Tree {
    pub child: Child,
    stopped: bool,
    #[cfg(windows)]
    job: std::os::windows::io::OwnedHandle,
}

impl Tree {
    pub fn spawn(command: &mut Command) -> Result<Self> {
        #[cfg(windows)]
        use std::os::windows::{io::AsRawHandle, process::CommandExt};
        #[cfg(windows)]
        use windows_sys::Win32::System::JobObjects::AssignProcessToJobObject;
        #[cfg(unix)]
        {
            use std::os::unix::process::CommandExt;
            command.process_group(0);
        }
        #[cfg(windows)]
        let job = {
            // CREATE_NO_WINDOW avoids console flashes for desktop invocations.
            command.creation_flags(0x08000000);
            create_job()?
        };
        #[allow(unused_mut)]
        let mut child = command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()?;
        #[cfg(windows)]
        // SAFETY: Both live handles are borrowed only during the assignment.
        if unsafe { AssignProcessToJobObject(job.as_raw_handle(), child.as_raw_handle()) } == 0 {
            let error = std::io::Error::last_os_error();
            let _ = child.kill();
            let _ = child.wait();
            return Err(error.into());
        }
        Ok(Self {
            child,
            stopped: false,
            #[cfg(windows)]
            job,
        })
    }

    pub fn stop(&mut self) {
        if self.stopped {
            return;
        }
        self.stopped = true;
        #[cfg(unix)]
        // SAFETY: The child was spawned in a fresh group with its PID as PGID.
        unsafe {
            libc::kill(-(self.child.id() as i32), libc::SIGKILL);
        }
        #[cfg(windows)]
        {
            use std::os::windows::io::AsRawHandle;
            use windows_sys::Win32::System::JobObjects::TerminateJobObject;
            // SAFETY: The job handle remains owned by this invocation.
            unsafe {
                TerminateJobObject(self.job.as_raw_handle(), 1);
            }
        }
    }
}

impl Drop for Tree {
    fn drop(&mut self) {
        self.stop();
        let _ = self.child.wait();
    }
}

#[cfg(windows)]
fn create_job() -> Result<std::os::windows::io::OwnedHandle> {
    use std::{
        os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle},
        ptr::null,
    };
    use windows_sys::Win32::System::JobObjects::*;
    // SAFETY: The job is unnamed and uses default security attributes. A
    // successful call transfers ownership of the new handle to this function.
    let raw = unsafe { CreateJobObjectW(null(), null()) };
    if raw.is_null() {
        return Err(std::io::Error::last_os_error().into());
    }
    // SAFETY: This is the only owner of the newly allocated handle.
    let handle = unsafe { OwnedHandle::from_raw_handle(raw) };
    let mut limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
    limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
    // SAFETY: The structure matches the information class and is live for the call.
    if unsafe {
        SetInformationJobObject(
            handle.as_raw_handle(),
            JobObjectExtendedLimitInformation,
            (&raw const limits).cast(),
            std::mem::size_of_val(&limits) as u32,
        )
    } == 0
    {
        return Err(std::io::Error::last_os_error().into());
    }
    Ok(handle)
}
