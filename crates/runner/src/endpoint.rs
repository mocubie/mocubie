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
        fs, io,
        os::unix::{
            fs::DirBuilderExt,
            net::{SocketAddr, UnixListener, UnixStream},
        },
        path::{Path, PathBuf},
    };

    pub struct Listener {
        pub endpoint: PathBuf,
        listener: UnixListener,
    }

    impl Listener {
        pub fn new() -> io::Result<Self> {
            Self::in_temp(&std::env::temp_dir())
        }

        fn in_temp(temp: &Path) -> io::Result<Self> {
            // macOS has a 104-byte sun_path. A custom TMPDIR can exceed it
            // before the socket name is added. Hosts also change directory.
            let name = format!("mc-{}", uuid::Uuid::new_v4().simple());
            let mut dir = temp.join(&name);
            if !dir.is_absolute() || SocketAddr::from_pathname(dir.join("s")).is_err() {
                dir = Path::new("/tmp").join(name);
            }
            // Keep the channel private even under a shared temporary directory.
            fs::DirBuilder::new().mode(0o700).create(&dir)?;
            let endpoint = dir.join("s");
            let listener = UnixListener::bind(&endpoint).inspect_err(|_| {
                let _ = fs::remove_dir(&dir);
            })?;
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
            let _ = fs::remove_file(&self.endpoint);
            let _ = fs::remove_dir(self.endpoint.parent().unwrap());
        }
    }

    #[test]
    fn long_temporary_paths_use_a_short_private_socket() -> io::Result<()> {
        use std::os::unix::fs::PermissionsExt;
        let temp = std::env::temp_dir().join("目录".repeat(40));
        let listener = Listener::in_temp(&temp)?;
        let dir = listener.endpoint.parent().unwrap().to_owned();
        assert_eq!(fs::metadata(&dir)?.permissions().mode() & 0o077, 0);
        let _client = UnixStream::connect(&listener.endpoint)?;
        let _stream = listener.accept()?;
        drop(listener);
        assert!(!dir.exists());
        Ok(())
    }
}
pub(crate) use platform::Listener;
