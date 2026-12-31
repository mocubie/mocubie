//! One private data channel per host. No ports or background service required.

#[cfg(windows)]
mod platform {
    use std::{
        fs::File,
        io,
        os::windows::io::{AsRawHandle, FromRawHandle},
        ptr::{null, null_mut},
    };
    use windows_sys::Win32::{
        Foundation::{
            ERROR_NO_DATA, ERROR_PIPE_CONNECTED, ERROR_PIPE_LISTENING, INVALID_HANDLE_VALUE,
        },
        Storage::FileSystem::{FILE_FLAG_FIRST_PIPE_INSTANCE, PIPE_ACCESS_DUPLEX},
        System::Pipes::{
            ConnectNamedPipe, CreateNamedPipeW, PIPE_NOWAIT, PIPE_REJECT_REMOTE_CLIENTS, PIPE_WAIT,
            SetNamedPipeHandleState,
        },
    };

    pub struct Listener {
        pub endpoint: String,
        pipe: File,
    }

    impl Listener {
        pub fn new() -> io::Result<Self> {
            let endpoint = format!(r"\\.\pipe\mocubie-{}", uuid::Uuid::new_v4());
            let name: Vec<_> = endpoint.encode_utf16().chain([0]).collect();
            // SAFETY: The pipe name is NUL terminated and valid for this call.
            let raw = unsafe {
                CreateNamedPipeW(
                    name.as_ptr(),
                    PIPE_ACCESS_DUPLEX | FILE_FLAG_FIRST_PIPE_INSTANCE,
                    PIPE_REJECT_REMOTE_CLIENTS | PIPE_NOWAIT,
                    1,
                    4096,
                    65536,
                    0,
                    null(),
                )
            };
            if raw == INVALID_HANDLE_VALUE {
                return Err(io::Error::last_os_error());
            }
            // SAFETY: This fresh handle is now owned exclusively by the file.
            let pipe = unsafe { File::from_raw_handle(raw) };
            Ok(Self { endpoint, pipe })
        }

        pub fn accept(&self) -> io::Result<File> {
            let handle = self.pipe.as_raw_handle();
            // SAFETY: This is a live synchronous pipe handle opened in polling mode.
            if unsafe { ConnectNamedPipe(handle, null_mut()) } == 0 {
                let error = io::Error::last_os_error();
                match error.raw_os_error().map(|e| e as u32) {
                    Some(ERROR_PIPE_LISTENING) => return Err(io::ErrorKind::WouldBlock.into()),
                    // Short commands can finish before the first poll. Drain any
                    // data already in the pipe even after the client disconnects.
                    Some(ERROR_PIPE_CONNECTED | ERROR_NO_DATA) => (),
                    _ => return Err(error),
                }
            }
            // SAFETY: Switch the live handle to blocking byte reads on the reader thread.
            if unsafe { SetNamedPipeHandleState(handle, &PIPE_WAIT, null(), null()) } == 0 {
                return Err(io::Error::last_os_error());
            }
            self.pipe.try_clone()
        }
    }
}

#[cfg(unix)]
mod platform {
    use std::{
        io,
        os::unix::net::{UnixListener, UnixStream},
        path::PathBuf,
    };

    pub struct Listener {
        pub endpoint: PathBuf,
        listener: UnixListener,
    }

    impl Listener {
        pub fn new() -> io::Result<Self> {
            // Keep socket names short enough for platforms with 104-byte sun_path.
            let endpoint =
                std::env::temp_dir().join(format!("mc-{}", uuid::Uuid::new_v4().simple()));
            let listener = UnixListener::bind(&endpoint)?;
            let this = Self { endpoint, listener };
            this.listener.set_nonblocking(true)?;
            Ok(this)
        }
        pub fn accept(&self) -> io::Result<UnixStream> {
            let (stream, _) = self.listener.accept()?;
            stream.set_nonblocking(false)?;
            Ok(stream)
        }
    }

    impl Drop for Listener {
        fn drop(&mut self) {
            let _ = std::fs::remove_file(&self.endpoint);
        }
    }
}
pub(crate) use platform::Listener;
