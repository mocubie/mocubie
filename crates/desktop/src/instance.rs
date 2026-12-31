//! Desktop-only, one owner per user's configuration anchor. The rendezvous
//! never contains a request on disk. The wire format cannot start a run or
//! supply a manifest, executable, stored settings or a different library.
use super::Target;
use anyhow::{Context, Result, ensure};
use mocubie_core::{Store, manifest};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    fs,
    io::{self, Write},
    path::{Path, PathBuf},
    sync::mpsc,
    thread,
    time::{Duration, Instant},
};

const TIMEOUT: Duration = Duration::from_secs(10);
const MAX_FRAME: usize = 8 * 1024 * 1024;
const POLL: Duration = Duration::from_millis(8);

#[derive(Serialize, Deserialize)]
#[serde(tag = "action", rename_all = "camelCase", deny_unknown_fields)]
enum Intent {
    Library {},
    Develop {
        directory: PathBuf,
    },
    Open {
        package: String,
        directory: Option<PathBuf>,
        app: String,
        request: Value,
    },
}

fn validate_draft(app: &Value, request: &mut Value, sender: bool) -> Result<()> {
    for (section, values) in request.as_object_mut().context("Expected an app request")? {
        ensure!(
            matches!(section.as_str(), "inputs" | "params"),
            "Unknown request section"
        );
        for (id, value) in values.as_object_mut().context("Expected an object")? {
            let field = app[section.as_str()].get(id).context("Unknown app field")?;
            if section == "inputs" && manifest::batch_input(app) == Some(id) && value.is_string() {
                *value = Value::Array(vec![value.take()]);
            }
            if field["type"] == "file" || field["type"] == "directory" || field["type"].is_array() {
                let paths = match &mut *value {
                    Value::Array(items) => items.as_mut_slice(),
                    other => std::slice::from_mut(other),
                };
                for item in paths {
                    if item.is_null() {
                        continue;
                    }
                    let raw = item
                        .as_str()
                        .filter(|p| !p.trim().is_empty())
                        .context("Invalid path")?;
                    ensure!(
                        sender || Path::new(raw).is_absolute(),
                        "Unexpected relative path"
                    );
                    if sender {
                        *item = serde_json::to_value(std::path::absolute(raw)?)?;
                    }
                }
            }
            // The user may still add files or finish an extensionless save name.
            let mut draft = field.clone();
            if let Some(map) = draft.as_object_mut() {
                map.remove("minItems");
                if field["mode"] == "save"
                    && value
                        .as_str()
                        .is_some_and(|p| Path::new(p).extension().is_none())
                {
                    map.remove("filters");
                    map.remove("extensions");
                }
            }
            manifest::validate_value(&draft, value, false)
                .with_context(|| format!("Invalid {section}.{id}"))?;
        }
    }
    Ok(())
}

impl Intent {
    fn prepare(target: &mut Option<Target>) -> Result<Self> {
        let Some((pkg, id, request)) = target else {
            return Ok(Self::Library {});
        };
        if id.is_empty() {
            ensure!(pkg.development, "Expected a development package");
            return Ok(Self::Develop {
                directory: pkg.root.clone(),
            });
        }
        let app = pkg.manifest["apps"]
            .get(id.as_str())
            .context("Unknown app")?;
        validate_draft(app, request, true)?;
        Ok(Self::Open {
            package: pkg.id().to_owned(),
            directory: pkg.development.then(|| pkg.root.clone()),
            app: id.clone(),
            request: request.clone(),
        })
    }

    fn resolve(self, store: &Store) -> Result<Option<Target>> {
        match self {
            Self::Library {} => Ok(None),
            Self::Develop { directory } => {
                ensure!(
                    directory.is_absolute(),
                    "Unexpected relative development path"
                );
                Ok(Some((store.dev(&directory)?, String::new(), json!({}))))
            }
            Self::Open {
                package,
                directory,
                app,
                mut request,
            } => {
                ensure!(
                    !app.is_empty() && !app.contains([':', '/']),
                    "Invalid app ID"
                );
                let pkg = if let Some(path) = directory {
                    ensure!(path.is_absolute(), "Unexpected relative development path");
                    let pkg = store.open_development(&path)?;
                    ensure!(
                        pkg.id() == package && pkg.root == path,
                        "Development source changed"
                    );
                    pkg
                } else {
                    store.get(&package)?
                };
                let spec = pkg.manifest["apps"].get(&app).context("Unknown app")?;
                validate_draft(spec, &mut request, false)?;
                Ok(Some((pkg, app, request)))
            }
        }
    }
}

pub(super) struct Pending {
    key: String,
    intent: Intent,
    pub acknowledge: mpsc::Sender<bool>,
    pub deadline: Instant,
}

#[derive(Clone, Copy)]
pub(super) enum IntentKind<'a> {
    Library,
    Develop,
    App(&'a str),
}

impl IntentKind<'_> {
    pub fn allowed(self, working: bool, changing_package: Option<&str>) -> bool {
        match self {
            Self::Library => true,
            Self::Develop => !working,
            Self::App(id) => changing_package != Some(id),
        }
    }
}

impl Pending {
    pub fn kind(&self) -> IntentKind<'_> {
        match &self.intent {
            Intent::Library {} => IntentKind::Library,
            Intent::Develop { .. }
            | Intent::Open {
                directory: Some(_), ..
            } => IntentKind::Develop,
            Intent::Open { package, .. } => IntentKind::App(package),
        }
    }
    pub fn resolve(self) -> Result<(Store, Option<Target>)> {
        // Re-read the locator so storage migrations do not split the owner.
        let store = Store::discover()?;
        ensure!(library_key(&store)? == self.key, "Library changed");
        let target = self.intent.resolve(&store)?;
        Ok((store, target))
    }
}

fn library_key(store: &Store) -> Result<String> {
    fs::create_dir_all(store.anchor())?;
    let anchor = fs::canonicalize(store.anchor())?;
    Ok(format!(
        "{:x}",
        Sha256::digest(anchor.as_os_str().as_encoded_bytes())
    ))
}

enum Role {
    Owner(platform::Listener),
    Client(platform::Stream),
}

fn elect(key: &str) -> io::Result<Role> {
    let start = Instant::now();
    loop {
        match platform::claim(key) {
            Err(e) if e.kind() == io::ErrorKind::WouldBlock && start.elapsed() < TIMEOUT => {
                thread::sleep(POLL)
            }
            other => return other,
        }
    }
}

pub(super) fn enter(
    store: &Store,
    target: &mut Option<Target>,
) -> Result<Option<smol::channel::Receiver<Pending>>> {
    let intent = Intent::prepare(target)?;
    let key = library_key(store)?;
    match elect(&key).context("Cannot contact the desktop for this library")? {
        Role::Client(mut stream) => {
            forward(&mut stream, &intent).context("Cannot open the requested desktop window")?;
            Ok(None)
        }
        Role::Owner(listener) => {
            let (tx, rx) = smol::channel::bounded(1);
            thread::Builder::new()
                .name("mocubie-desktop-ipc".into())
                .spawn(move || {
                    while !tx.is_closed() {
                        let _ = listener.accept(|mut stream| {
                            serve(&mut stream, |intent| {
                                let (acknowledge, result) = mpsc::channel();
                                let deadline = Instant::now() + TIMEOUT;
                                tx.try_send(Pending {
                                    key: key.clone(),
                                    intent,
                                    acknowledge,
                                    deadline,
                                })
                                .map_err(|_| anyhow::anyhow!("Desktop unavailable"))?;
                                Ok(result.recv_timeout(TIMEOUT)?)
                            })
                        });
                        thread::sleep(Duration::from_millis(35));
                    }
                })?;
            Ok(Some(rx))
        }
    }
}

// A fixed deadline (not per byte) bounds a stalled or incomplete request.
fn transfer(
    mut buffer: &mut [u8],
    deadline: Instant,
    mut operation: impl FnMut(&mut [u8]) -> io::Result<usize>,
) -> io::Result<()> {
    while !buffer.is_empty() {
        if Instant::now() >= deadline {
            return Err(io::ErrorKind::TimedOut.into());
        }
        match operation(buffer) {
            Ok(0) => return Err(io::ErrorKind::UnexpectedEof.into()),
            Ok(n) => buffer = &mut buffer[n..],
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) if platform::pending(&e) => thread::sleep(POLL),
            Err(e) => return Err(e),
        }
    }
    Ok(())
}

fn forward(stream: &mut platform::Stream, intent: &Intent) -> Result<()> {
    let mut bytes = serde_json::to_vec(intent)?;
    ensure!(bytes.len() <= MAX_FRAME, "Desktop request too large");
    let deadline = Instant::now() + TIMEOUT;
    transfer(&mut (bytes.len() as u32).to_le_bytes(), deadline, |b| {
        stream.write(b)
    })?;
    transfer(&mut bytes, deadline, |b| {
        // Keep writes below a pipe instance's buffer capacity.
        match stream.write(&b[..b.len().min(16 * 1024)]) {
            // A nonblocking byte-mode named pipe may accept zero bytes if full.
            Ok(0) => Err(io::ErrorKind::WouldBlock.into()),
            result => result,
        }
    })?;
    let mut response = [0];
    transfer(&mut response, Instant::now() + 2 * TIMEOUT, |b| {
        platform::read(stream, b)
    })?;
    // Acknowledge the reply before the named pipe instance disconnects.
    let _ = stream.write(&[1]);
    ensure!(
        response == [1],
        "Desktop rejected the request. Check the package and storage status"
    );
    Ok(())
}

fn serve(stream: &mut platform::Stream, handle: impl FnOnce(Intent) -> Result<bool>) -> Result<()> {
    let mut size = [0; 4];
    let deadline = Instant::now() + TIMEOUT;
    transfer(&mut size, deadline, |b| platform::read(stream, b))?;
    let len = u32::from_le_bytes(size) as usize;
    ensure!(len <= MAX_FRAME, "Oversized desktop request");
    let mut bytes = vec![0; len];
    transfer(&mut bytes, deadline, |b| platform::read(stream, b))?;
    let accepted = serde_json::from_slice(&bytes)
        .ok()
        .and_then(|intent| handle(intent).ok())
        .unwrap_or(false);
    let deadline = Instant::now() + Duration::from_secs(1);
    transfer(&mut [u8::from(accepted)], deadline, |b| stream.write(b))?;
    transfer(&mut [0], deadline, |b| platform::read(stream, b))?;
    Ok(())
}

#[cfg(windows)]
mod platform {
    use super::{Result, Role};
    use sha2::{Digest, Sha256};
    use std::{
        fs::{File, OpenOptions},
        io,
        os::windows::{
            fs::OpenOptionsExt,
            io::{AsRawHandle, FromRawHandle, OwnedHandle},
        },
        ptr::{null, null_mut},
    };
    use windows_sys::Win32::{
        Foundation::{
            ERROR_ACCESS_DENIED, ERROR_NO_DATA, ERROR_PIPE_BUSY, ERROR_PIPE_CONNECTED,
            ERROR_PIPE_LISTENING, INVALID_HANDLE_VALUE, LocalFree,
        },
        Security::{
            Authorization::{
                ConvertSidToStringSidW, ConvertStringSecurityDescriptorToSecurityDescriptorW,
            },
            GetTokenInformation, SECURITY_ATTRIBUTES, TOKEN_INFORMATION_CLASS,
            TOKEN_MANDATORY_LABEL, TOKEN_QUERY, TOKEN_STATISTICS, TOKEN_USER, TokenIntegrityLevel,
            TokenStatistics, TokenUser,
        },
        Storage::FileSystem::{
            FILE_FLAG_FIRST_PIPE_INSTANCE, PIPE_ACCESS_DUPLEX, SECURITY_IDENTIFICATION,
        },
        System::{
            Pipes::{
                ConnectNamedPipe, CreateNamedPipeW, DisconnectNamedPipe,
                GetNamedPipeClientProcessId, GetNamedPipeServerProcessId, PIPE_NOWAIT,
                PIPE_REJECT_REMOTE_CLIENTS, PeekNamedPipe, SetNamedPipeHandleState,
            },
            Threading::{OpenProcess, OpenProcessToken, PROCESS_QUERY_LIMITED_INFORMATION},
        },
        UI::WindowsAndMessaging::AllowSetForegroundWindow,
    };

    pub type Stream = File;

    pub fn read(pipe: &mut Stream, buffer: &mut [u8]) -> io::Result<usize> {
        use std::io::Read;
        let mut available = 0;
        // SAFETY: This thread is the only reader. Probe the byte count first:
        // File::read can report an empty nonblocking pipe as EOF on Windows.
        if unsafe {
            PeekNamedPipe(
                pipe.as_raw_handle(),
                null_mut(),
                0,
                null_mut(),
                &mut available,
                null_mut(),
            )
        } == 0
        {
            return Err(io::Error::last_os_error());
        }
        if available == 0 {
            return Err(io::ErrorKind::WouldBlock.into());
        }
        let size = buffer.len().min(available as usize);
        pipe.read(&mut buffer[..size])
    }

    #[derive(PartialEq)]
    struct Identity {
        sid: String,
        integrity: String,
        logon: (i32, u32),
    }

    fn token_sid(token: &OwnedHandle, class: TOKEN_INFORMATION_CLASS) -> io::Result<String> {
        // Both structs include an inline SID following their header. The buffer
        // must stay put until ConvertSidToStringSidW has consumed its pointer.
        let mut info = [0_usize; 128];
        let mut len = 0;
        let mut text = null_mut();
        // SAFETY: GetTokenInformation bounds checks the aligned storage. The
        // selected structure matches the requested information class.
        unsafe {
            if GetTokenInformation(
                token.as_raw_handle(),
                class,
                info.as_mut_ptr().cast(),
                size_of_val(&info) as u32,
                &mut len,
            ) == 0
            {
                return Err(io::Error::last_os_error());
            }
            let sid = if class == TokenUser {
                (*info.as_ptr().cast::<TOKEN_USER>()).User.Sid
            } else {
                assert_eq!(class, TokenIntegrityLevel);
                (*info.as_ptr().cast::<TOKEN_MANDATORY_LABEL>()).Label.Sid
            };
            if ConvertSidToStringSidW(sid, &mut text) == 0 {
                return Err(io::Error::last_os_error());
            }
            let mut n = 0;
            while *text.add(n) != 0 {
                n += 1;
            }
            let sid = String::from_utf16_lossy(std::slice::from_raw_parts(text, n));
            LocalFree(text.cast());
            Ok(sid)
        }
    }

    fn identity(pid: u32) -> io::Result<Identity> {
        let mut stats = TOKEN_STATISTICS::default();
        let mut len = 0;
        // SAFETY: Fresh process and token handles are each transferred to a
        // single owner. The statistics buffer is a complete TOKEN_STATISTICS.
        let token = unsafe {
            let raw = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
            if raw.is_null() {
                return Err(io::Error::last_os_error());
            }
            let process = OwnedHandle::from_raw_handle(raw);
            let mut raw = null_mut();
            if OpenProcessToken(process.as_raw_handle(), TOKEN_QUERY, &mut raw) == 0 {
                return Err(io::Error::last_os_error());
            }
            let token = OwnedHandle::from_raw_handle(raw);
            if GetTokenInformation(
                token.as_raw_handle(),
                TokenStatistics,
                (&mut stats as *mut TOKEN_STATISTICS).cast(),
                size_of_val(&stats) as u32,
                &mut len,
            ) == 0
            {
                return Err(io::Error::last_os_error());
            }
            token
        };
        Ok(Identity {
            sid: token_sid(&token, TokenUser)?,
            integrity: token_sid(&token, TokenIntegrityLevel)?,
            logon: (
                stats.AuthenticationId.HighPart,
                stats.AuthenticationId.LowPart,
            ),
        })
    }

    pub struct Listener {
        pipe: File,
        user: Identity,
    }

    fn verify(pipe: &File, user: &Identity, server: bool) -> io::Result<()> {
        let mut pid = 0;
        let query = if server {
            GetNamedPipeServerProcessId
        } else {
            GetNamedPipeClientProcessId
        };
        // SAFETY: The handle refers to a connected local pipe; pid is writable.
        if unsafe { query(pipe.as_raw_handle(), &mut pid) } == 0 {
            return Err(io::Error::last_os_error());
        }
        if identity(pid)? != *user {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        if server {
            // SAFETY: Grant only the verified owner permission to focus its window.
            unsafe {
                AllowSetForegroundWindow(pid);
            }
        }
        Ok(())
    }

    pub(super) fn claim(key: &str) -> io::Result<Role> {
        let user = identity(std::process::id())?;
        let namespace = format!("{}:{}:{:?}:{key}", user.sid, user.integrity, user.logon);
        let path = format!(r"\\.\pipe\mocubie-ui-{:x}", Sha256::digest(namespace));
        let name: Vec<_> = path.encode_utf16().chain([0]).collect();
        // A protected DACL restricts all pipe access to the current user.
        let acl: Vec<_> = format!("D:P(A;;GA;;;{})", user.sid)
            .encode_utf16()
            .chain([0])
            .collect();
        let mut descriptor = null_mut();
        // SAFETY: Both strings are NUL terminated. The security descriptor is
        // valid through pipe creation and freed even if the name is occupied.
        let created = unsafe {
            if ConvertStringSecurityDescriptorToSecurityDescriptorW(
                acl.as_ptr(),
                1,
                &mut descriptor,
                null_mut(),
            ) == 0
            {
                return Err(io::Error::last_os_error());
            }
            let security = SECURITY_ATTRIBUTES {
                nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
                lpSecurityDescriptor: descriptor,
                bInheritHandle: 0,
            };
            let pipe = CreateNamedPipeW(
                name.as_ptr(),
                PIPE_ACCESS_DUPLEX | FILE_FLAG_FIRST_PIPE_INSTANCE,
                PIPE_REJECT_REMOTE_CLIENTS | PIPE_NOWAIT,
                1,
                4096,
                65536,
                0,
                &security,
            );
            let result = if pipe == INVALID_HANDLE_VALUE {
                Err(io::Error::last_os_error())
            } else {
                Ok(File::from_raw_handle(pipe))
            };
            LocalFree(descriptor);
            result
        };
        match created {
            Ok(pipe) => return Ok(Role::Owner(Listener { pipe, user })),
            Err(e)
                if matches!(
                    e.raw_os_error().map(|e| e as u32),
                    Some(ERROR_ACCESS_DENIED | ERROR_PIPE_BUSY)
                ) => {}
            Err(e) => return Err(e),
        }
        let pipe = match OpenOptions::new()
            .read(true)
            .write(true)
            .security_qos_flags(SECURITY_IDENTIFICATION)
            .open(path)
        {
            Ok(pipe) => pipe,
            Err(e)
                if e.kind() == io::ErrorKind::NotFound
                    || e.raw_os_error() == Some(ERROR_PIPE_BUSY as i32) =>
            {
                return Err(io::ErrorKind::WouldBlock.into());
            }
            Err(e) => return Err(e),
        };
        verify(&pipe, &user, true)?;
        // SAFETY: Only switch this client's synchronous handle to polling mode.
        if unsafe { SetNamedPipeHandleState(pipe.as_raw_handle(), &PIPE_NOWAIT, null(), null()) }
            == 0
        {
            return Err(io::Error::last_os_error());
        }
        Ok(Role::Client(pipe))
    }

    impl Listener {
        pub fn accept(&self, handle: impl FnOnce(Stream) -> Result<()>) -> Result<()> {
            let raw = self.pipe.as_raw_handle();
            // SAFETY: The synchronously created instance remains owned by self
            // through connection, dispatch and disconnect, all on one thread.
            if unsafe { ConnectNamedPipe(raw, null_mut()) } == 0 {
                let err = io::Error::last_os_error();
                match err.raw_os_error().map(|e| e as u32) {
                    Some(ERROR_PIPE_LISTENING) => return Ok(()),
                    Some(ERROR_PIPE_CONNECTED | ERROR_NO_DATA) => {}
                    _ => return Err(err.into()),
                }
            }
            let result = (|| {
                verify(&self.pipe, &self.user, false)?;
                handle(self.pipe.try_clone()?)
            })();
            // SAFETY: The handler finished and its duplicate has closed.
            unsafe {
                DisconnectNamedPipe(raw);
            }
            result
        }
    }

    pub fn pending(error: &io::Error) -> bool {
        error.kind() == io::ErrorKind::WouldBlock
            || error.raw_os_error() == Some(ERROR_NO_DATA as i32)
    }
}

#[cfg(unix)]
mod platform {
    use super::{Result, Role};
    use std::{
        fs::{self, DirBuilder, File, OpenOptions, TryLockError},
        io,
        os::unix::{
            fs::{DirBuilderExt, FileTypeExt, MetadataExt, OpenOptionsExt},
            net::{UnixListener, UnixStream},
        },
        path::PathBuf,
    };
    pub type Stream = UnixStream;
    pub fn read(stream: &mut Stream, buffer: &mut [u8]) -> io::Result<usize> {
        use std::io::Read;
        stream.read(buffer)
    }
    pub struct Listener {
        endpoint: PathBuf,
        listener: UnixListener,
        _guard: File,
    }

    fn directory() -> io::Result<PathBuf> {
        // SAFETY: geteuid reads the calling process's effective user ID.
        let uid = unsafe { libc::geteuid() };
        // Keep sun_path below the 104-byte limit even with a long HOME.
        let dir = PathBuf::from("/tmp").join(format!("mocubie-{uid}"));
        match DirBuilder::new().mode(0o700).create(&dir) {
            Ok(()) => {}
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
            Err(e) => return Err(e),
        }
        let meta = fs::symlink_metadata(&dir)?;
        if !meta.is_dir() || meta.uid() != uid || meta.mode() & 0o077 != 0 {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        Ok(dir)
    }

    pub(super) fn claim(key: &str) -> io::Result<Role> {
        let dir = directory()?;
        let endpoint = dir.join(format!("{key}.sock"));
        let guard = OpenOptions::new()
            .create(true)
            .mode(0o600)
            .truncate(false)
            .read(true)
            .write(true)
            .open(dir.join(format!("{key}.lock")))?;
        match guard.try_lock() {
            Ok(()) => {
                // A crashed owner's kernel lock is gone. Only remove a socket
                // under the lock, never an unrelated path or symlink.
                match fs::symlink_metadata(&endpoint) {
                    Ok(meta) if meta.file_type().is_socket() => fs::remove_file(&endpoint)?,
                    Ok(_) => return Err(io::ErrorKind::AlreadyExists.into()),
                    Err(e) if e.kind() == io::ErrorKind::NotFound => {}
                    Err(e) => return Err(e),
                }
                let listener = UnixListener::bind(&endpoint)?;
                listener.set_nonblocking(true)?;
                Ok(Role::Owner(Listener {
                    endpoint,
                    listener,
                    _guard: guard,
                }))
            }
            Err(TryLockError::WouldBlock) => match UnixStream::connect(endpoint) {
                Ok(stream) => {
                    stream.set_nonblocking(true)?;
                    Ok(Role::Client(stream))
                }
                Err(e)
                    if matches!(
                        e.kind(),
                        io::ErrorKind::ConnectionRefused | io::ErrorKind::NotFound
                    ) =>
                {
                    Err(io::ErrorKind::WouldBlock.into())
                }
                Err(e) => Err(e),
            },
            Err(TryLockError::Error(e)) => Err(e),
        }
    }
    impl Listener {
        pub fn accept(&self, handle: impl FnOnce(Stream) -> Result<()>) -> Result<()> {
            match self.listener.accept() {
                Ok((stream, _)) => {
                    stream.set_nonblocking(true)?;
                    handle(stream)
                }
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => Ok(()),
                Err(e) => Err(e.into()),
            }
        }
    }
    impl Drop for Listener {
        fn drop(&mut self) {
            let _ = fs::remove_file(&self.endpoint);
        }
    }
    pub fn pending(error: &io::Error) -> bool {
        error.kind() == io::ErrorKind::WouldBlock
    }
}

#[cfg(test)]
mod tests {
    use super::{Intent, Role, elect, forward, library_key, serve, validate_draft};
    use mocubie_core::Store;
    use serde_json::json;
    use std::{
        fs,
        path::Path,
        sync::{Arc, Barrier},
        thread,
        time::{Duration, Instant},
    };

    #[test]
    fn package_change_only_blocks_related_apps_and_development_loads() {
        use super::IntentKind::*;
        assert!(Library.allowed(true, Some("one")));
        assert!(App("two").allowed(true, Some("one")));
        assert!(!App("one").allowed(true, Some("one")));
        assert!(App("one").allowed(true, None));
        assert!(!Develop.allowed(true, None));
        assert!(Develop.allowed(false, None));
    }

    #[test]
    fn process_handoff_recovers_after_an_unclean_owner_exit() {
        use std::process::{Command, Stdio};
        const MODE: &str = "MOCUBIE_TEST_IPC_ROLE";
        if let Ok(role) = std::env::var(MODE) {
            let store = Store::discover().unwrap();
            if role == "stale" {
                let Role::Owner(listener) = elect(&library_key(&store).unwrap()).unwrap() else {
                    panic!()
                };
                // Simulate a shutdown with no socket cleanup. The OS will
                // close every process handle at exit.
                std::mem::forget(listener);
            } else {
                assert!(super::enter(&store, &mut None).unwrap().is_none());
            }
            return;
        }
        let root = std::env::temp_dir().join(uuid::Uuid::new_v4().to_string());
        let start = |role: &str| {
            let mut cmd = Command::new(std::env::current_exe().unwrap());
            cmd.args([
                "--exact",
                "instance::tests::process_handoff_recovers_after_an_unclean_owner_exit",
            ])
            .env("MOCUBIE_HOME", &root)
            .env(MODE, role)
            .stdout(Stdio::null());
            #[cfg(windows)]
            {
                use std::os::windows::process::CommandExt;
                cmd.creation_flags(windows_sys::Win32::System::Threading::CREATE_NO_WINDOW);
            }
            cmd.spawn().unwrap()
        };
        assert!(start("stale").wait().unwrap().success());
        let store = Store::new(&root).unwrap();
        let Role::Owner(listener) = elect(&library_key(&store).unwrap()).unwrap() else {
            panic!()
        };
        let mut child = start("client");
        let mut delivered = false;
        let then = Instant::now();
        while !delivered {
            assert!(then.elapsed() < Duration::from_secs(10));
            listener
                .accept(|mut stream| {
                    serve(&mut stream, |intent| {
                        delivered = matches!(intent, Intent::Library {});
                        Ok(delivered)
                    })
                })
                .unwrap();
            thread::sleep(Duration::from_millis(5));
        }
        assert!(child.wait().unwrap().success());
        assert_eq!(fs::read_dir(&root).unwrap().count(), 0);
        fs::remove_dir(root).unwrap();
    }

    #[test]
    fn identities_are_per_anchor_even_after_a_root_migration() {
        let root = std::env::temp_dir().join(uuid::Uuid::new_v4().to_string());
        let a = Store::new(root.join("profile")).unwrap();
        let key = library_key(&a).unwrap();
        assert_eq!(
            key,
            library_key(&Store::new(root.join("profile/.")).unwrap()).unwrap()
        );
        assert_ne!(
            key,
            library_key(&Store::new(root.join("other")).unwrap()).unwrap()
        );
        fs::write(
            a.anchor().join("storage.json"),
            serde_json::to_vec(&json!({"root":root.join("moved")})).unwrap(),
        )
        .unwrap();
        assert_eq!(key, library_key(&Store::new(a.anchor()).unwrap()).unwrap());
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn opening_a_development_app_preserves_and_rechecks_its_source() {
        let root = std::env::temp_dir().join(uuid::Uuid::new_v4().to_string());
        let store = Store::new(root.join("library")).unwrap();
        let src = root.join("example");
        fs::create_dir_all(&src).unwrap();
        let manifest = r#"
manifest: 1
id: org.example.guide
name: Guide
hostApi: "^0.1.0"
version: "0.1.0"
runtime: { type: nodejs, version: ">=22.15.0" }
apps:
  run: { name: Run, entry: main.mjs }
"#;
        let path = src.join("manifest.yaml");
        fs::write(&path, manifest).unwrap();
        fs::write(src.join("main.mjs"), "export function main() {}").unwrap();
        let pkg = store.open_development(&src).unwrap();
        let mut target = Some((pkg, "run".into(), json!({"inputs":{}, "params":{}})));
        let wire = serde_json::to_vec(&Intent::prepare(&mut target).unwrap()).unwrap();
        let resolve = || {
            serde_json::from_slice::<Intent>(&wire)
                .unwrap()
                .resolve(&store)
        };
        let (opened, app, _) = resolve().unwrap().unwrap();
        assert!(opened.development);
        assert_eq!(opened.root, target.as_ref().unwrap().0.root);
        assert_eq!(app, "run");
        fs::write(
            path,
            manifest.replace("org.example.guide", "org.example.other"),
        )
        .unwrap();
        assert!(resolve().is_err());
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn reject_non_desktop_actions_and_untrusted_payload_fields() {
        for value in [
            json!({"action":"run","app":"scan"}),
            json!({"action":"library","command":"install"}),
            json!({"action":"open","package":"pkg","app":"id","request":{},"entry":"unknown.py"}),
        ] {
            assert!(serde_json::from_value::<Intent>(value).is_err());
        }
        let app = json!({"inputs":{"files":{"type":"file","multiple":true}},
            "params":{"n":{"type":"integer"}}});
        for mut bad in [
            json!({"settings":{"key":"bad"}}),
            json!({"params":{"n":"bad"}}),
            json!({"params":{"path":5}}),
            json!({"inputs":{"files":["Cargo.toml"]}}),
        ] {
            assert!(validate_draft(&app, &mut bad, false).is_err());
        }
    }

    #[test]
    fn batch_handoff_wraps_one_file_or_folder_only_on_the_declared_input() {
        let app = json!({
            "batch":{"input":"inputs.source"},
            "inputs":{"source":{"type":["file","directory"],"multiple":true}, "other":{"type":"file"}}
        });
        for path in [".", "Cargo.toml"] {
            let mut request = json!({"inputs":{"source":path,"other":"Cargo.toml"}});
            validate_draft(&app, &mut request, true).unwrap();
            validate_draft(&app, &mut request, false).unwrap();
            assert_eq!(
                request["inputs"]["source"],
                json!([std::path::absolute(path).unwrap()])
            );
            assert!(request["inputs"]["other"].is_string());
        }
    }

    #[test]
    fn caller_resolves_relative_files_and_save_paths_for_the_owner() {
        let app = json!({"inputs":{"files":{"type":["file","directory"],"multiple":true,"minItems":3}},
            "params":{"path":{"type":"file","mode":"save","extensions":["json"]},"text":{"type":"string"}}});
        let mut req =
            json!({"inputs":{"files":[".",".."]},"params":{"path":"out","text":"./literal"}});
        validate_draft(&app, &mut req, true).unwrap();
        validate_draft(&app, &mut req, false).unwrap();
        for path in [
            &req["inputs"]["files"][0],
            &req["inputs"]["files"][1],
            &req["params"]["path"],
        ] {
            assert!(Path::new(path.as_str().unwrap()).is_absolute());
        }
        assert_eq!(req["params"]["text"], "./literal");
    }

    #[test]
    fn concurrent_callers_elect_one_owner_and_recover_when_it_exits() {
        const COUNT: usize = 5;
        let key = uuid::Uuid::new_v4().simple().to_string();
        let barrier = Arc::new(Barrier::new(COUNT));
        let participants: Vec<_> = (0..COUNT)
            .map(|_| {
                let key = key.clone();
                let barrier = barrier.clone();
                thread::spawn(move || {
                    barrier.wait();
                    match elect(&key).unwrap() {
                        Role::Owner(listener) => {
                            let start = Instant::now();
                            let mut count = 0;
                            while count < COUNT - 1 {
                                assert!(
                                    start.elapsed() < Duration::from_secs(10),
                                    "requests received: {count}"
                                );
                                listener
                                    .accept(|mut stream| {
                                        serve(&mut stream, |intent| {
                                            assert!(matches!(intent, Intent::Library {}));
                                            count += 1;
                                            Ok(true)
                                        })
                                    })
                                    .unwrap();
                                thread::sleep(Duration::from_millis(2));
                            }
                            1
                        }
                        Role::Client(mut stream) => {
                            forward(&mut stream, &Intent::Library {}).unwrap();
                            0
                        }
                    }
                })
            })
            .collect();
        assert_eq!(
            participants
                .into_iter()
                .map(|t| t.join().unwrap())
                .sum::<usize>(),
            1
        );
        assert!(matches!(elect(&key).unwrap(), Role::Owner(_)));
    }

    #[test]
    fn requests_larger_than_the_pipe_buffer_are_not_truncated_and_can_be_rejected() {
        let key = uuid::Uuid::new_v4().simple().to_string();
        let Role::Owner(listener) = elect(&key).unwrap() else {
            panic!()
        };
        let client = thread::spawn(move || {
            let Role::Client(mut stream) = elect(&key).unwrap() else {
                panic!()
            };
            let intent = Intent::Open {
                package: "pkg".into(),
                directory: None,
                app: "demo".into(),
                request: json!({"inputs":{"document":"z".repeat(256*1024)}}),
            };
            let err = forward(&mut stream, &intent).unwrap_err();
            assert!(err.to_string().contains("rejected"));
        });
        let start = Instant::now();
        let mut handled = false;
        while !handled {
            assert!(start.elapsed() < Duration::from_secs(10));
            listener
                .accept(|mut stream| {
                    serve(&mut stream, |intent| {
                        let Intent::Open { request, .. } = intent else {
                            panic!()
                        };
                        assert_eq!(
                            request["inputs"]["document"].as_str().unwrap().len(),
                            256 * 1024
                        );
                        handled = true;
                        Ok(false)
                    })
                })
                .unwrap();
            thread::sleep(Duration::from_millis(2));
        }
        client.join().unwrap();
    }
}
