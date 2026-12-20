//! Deep links (`voltrus-voltrus-tools:`, `voltrus-tools-mas:` in the Mac App
//! Store build, and `voltrus-tools:` URLs, see `vt_app_core::links`) and, on
//! Windows and Linux, one running instance per user.
//!
//! Windows opens a deep link, such as the Voltrus sign-in redirect or "Open
//! in Voltrus Tools" from Voltrus Commissioning, by starting the app with the
//! URL as its argument: through the MSIX manifest's `windows.protocol`
//! extensions, or through the registry keys of the unpackaged exe (see
//! `packaging/windows/README.md`; the installer writes them). Linux does the
//! same for a launcher that registers the `x-scheme-handler` types and passes
//! `%u`: the AppImage writes one at launch (`crate::linux_desktop`). A second
//! launch hands its URLs to the running instance over a named pipe (a Unix
//! socket in `$XDG_RUNTIME_DIR` on Linux) and exits, so the redirect reaches the window that started the sign-in and
//! two instances never write the same workspace file. The running instance
//! brings its window forward and passes the URLs on ([`receiver`]); an empty
//! batch is a plain second launch.

use std::sync::OnceLock;

use async_channel::{Receiver, Sender};

use vt_app_core::links::Build;

/// This build's link schemes: the Mac App Store build has its own sign-in
/// scheme, so a direct download on the same Mac never gets its redirect.
pub const BUILD: Build = if cfg!(feature = "store") {
    Build::AppStore
} else {
    Build::Direct
};

/// The schemes this build registers and reads.
pub const SCHEMES: [&str; 2] = BUILD.schemes();

/// The longest URL taken from the command line or the pipe.
const MAX_URL: usize = 8 * 1024;

/// Whether this process runs the app or handed its launch to another one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Instance {
    /// Run the app.
    First,
    /// A running instance took the launch: exit.
    Forwarded,
}

/// The arguments that are deep links of this app's schemes.
pub fn urls_in(args: &[String]) -> Vec<String> {
    args.iter()
        .map(|arg| arg.trim())
        .filter(|arg| is_deep_link(arg))
        .map(str::to_owned)
        .collect()
}

fn is_deep_link(text: &str) -> bool {
    text.len() <= MAX_URL
        && SCHEMES.iter().any(|scheme| {
            text.get(..scheme.len() + 1)
                .is_some_and(|prefix| prefix.eq_ignore_ascii_case(&format!("{scheme}:")))
        })
}

/// Launches waiting for the window, each the deep links of one launch.
type Queue = (Sender<Vec<String>>, Receiver<Vec<String>>);

fn queue() -> &'static Queue {
    static QUEUE: OnceLock<Queue> = OnceLock::new();
    QUEUE.get_or_init(|| async_channel::bounded(16))
}

/// Queue a launch for the window: its deep links, or none for a plain
/// second launch. Kept until the window reads them.
pub fn deliver(urls: Vec<String>) {
    let _ = queue().0.try_send(urls);
}

/// The launches handed to this instance, in order.
pub fn receiver() -> Receiver<Vec<String>> {
    queue().1.clone()
}

/// Windows and Linux: hand `urls` to the running instance if there is one,
/// or become the one that receives later launches. On macOS the system
/// sends links to the running app itself.
pub fn single_instance(urls: &[String]) -> Instance {
    #[cfg(windows)]
    {
        pipe::claim(urls)
    }
    #[cfg(target_os = "linux")]
    {
        socket::claim(urls)
    }
    #[cfg(not(any(windows, target_os = "linux")))]
    {
        let _ = urls;
        Instance::First
    }
}

/// Windows, before the sign-in goes to the browser: make sure the browser's
/// redirect starts this exe. The installer registers the schemes; a copy
/// from the portable zip (or one moved since) registers them here, per user
/// (`HKCU\Software\Classes`). The Store package declares them in its
/// manifest, so it is left alone. Elsewhere nothing to do.
pub fn ensure_registered() {
    #[cfg(windows)]
    registry::ensure();
}

/// One launch's message on the pipe: its deep links, one per line.
#[cfg_attr(not(any(windows, target_os = "linux")), allow(dead_code))]
fn encode(urls: &[String]) -> String {
    let mut message = String::new();
    for url in urls {
        message.push_str(url);
        message.push('\n');
    }
    message
}

/// The deep links in a message from the pipe; anything else is dropped.
#[cfg_attr(not(any(windows, target_os = "linux")), allow(dead_code))]
fn decode(message: &str) -> Vec<String> {
    message
        .lines()
        .map(str::trim)
        .filter(|line| is_deep_link(line))
        .map(str::to_owned)
        .collect()
}

#[cfg(windows)]
mod pipe {
    //! The named pipe `\\.\pipe\id.voltrus.tools-<user>`: inbound only,
    //! local clients only. The pipe's default security lets only this user
    //! (and administrators) write to it.

    use std::io::{self, Write as _};
    use std::time::Duration;

    use tokio::io::AsyncReadExt as _;
    use tokio::net::windows::named_pipe::{NamedPipeServer, ServerOptions};

    use super::{Instance, MAX_URL, decode, deliver, encode};

    /// `ERROR_PIPE_BUSY`: every instance of the pipe is serving a client.
    const PIPE_BUSY: i32 = 231;
    /// The most one launch may send.
    const MAX_MESSAGE: u64 = 4 * MAX_URL as u64;

    fn pipe_name() -> String {
        let user: String = std::env::var("USERNAME")
            .unwrap_or_default()
            .chars()
            .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
            .collect();
        format!(r"\\.\pipe\id.voltrus.tools-{user}")
    }

    pub(super) fn claim(urls: &[String]) -> Instance {
        let name = pipe_name();
        // Two launches at once: one creates the pipe first, the other then
        // finds it, so try both a few times.
        for _ in 0..20 {
            match forward(&name, urls) {
                Ok(()) => return Instance::Forwarded,
                Err(error) if error.raw_os_error() == Some(PIPE_BUSY) => {
                    std::thread::sleep(Duration::from_millis(50));
                    continue;
                }
                Err(_) => {}
            }
            match serve(name.clone()) {
                Ok(()) => return Instance::First,
                Err(_) => std::thread::sleep(Duration::from_millis(50)),
            }
        }
        // Neither worked: run anyway rather than refuse to start.
        eprintln!("voltrus-tools: could not reach or start the single-instance pipe");
        Instance::First
    }

    /// Send this launch to the instance serving `name`.
    fn forward(name: &str, urls: &[String]) -> io::Result<()> {
        let mut pipe = std::fs::OpenOptions::new().write(true).open(name)?;
        pipe.write_all(encode(urls).as_bytes())?;
        pipe.flush()
    }

    /// Own `name` (failing if another process does) and serve it on a
    /// thread of its own for the life of the app.
    fn serve(name: String) -> io::Result<()> {
        let (ready, created) = std::sync::mpsc::channel();
        std::thread::Builder::new()
            .name("vt-instance".into())
            .spawn(move || {
                let runtime = match tokio::runtime::Builder::new_current_thread()
                    .enable_io()
                    .build()
                {
                    Ok(runtime) => runtime,
                    Err(error) => {
                        let _ = ready.send(Err(error));
                        return;
                    }
                };
                runtime.block_on(async move {
                    let mut server = match options(true).create(&name) {
                        Ok(server) => server,
                        Err(error) => {
                            let _ = ready.send(Err(error));
                            return;
                        }
                    };
                    let _ = ready.send(Ok(()));
                    loop {
                        if server.connect().await.is_err() {
                            // A client that left early: wait for the next.
                            match options(false).create(&name) {
                                Ok(next) => server = next,
                                Err(_) => return,
                            }
                            continue;
                        }
                        let connected = server;
                        server = match options(false).create(&name) {
                            Ok(next) => next,
                            Err(_) => return,
                        };
                        tokio::spawn(read(connected));
                    }
                });
            })?;
        created
            .recv()
            .unwrap_or_else(|_| Err(io::Error::other("the pipe thread stopped")))
    }

    fn options(first: bool) -> ServerOptions {
        let mut options = ServerOptions::new();
        options
            .first_pipe_instance(first)
            .reject_remote_clients(true)
            .access_inbound(true)
            .access_outbound(false);
        options
    }

    async fn read(pipe: NamedPipeServer) {
        let mut bytes = Vec::new();
        if pipe.take(MAX_MESSAGE).read_to_end(&mut bytes).await.is_ok() {
            deliver(decode(&String::from_utf8_lossy(&bytes)));
        }
    }
}

#[cfg(windows)]
mod registry {
    use std::os::windows::process::CommandExt as _;
    use std::process::Command;

    use super::SCHEMES;

    /// `CREATE_NO_WINDOW`: no console flashes up for `reg.exe`.
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;

    fn reg(args: &[&str]) -> Option<std::process::Output> {
        Command::new("reg")
            .args(args)
            .creation_flags(CREATE_NO_WINDOW)
            .output()
            .ok()
    }

    pub(super) fn ensure() {
        let Ok(exe) = std::env::current_exe() else {
            return;
        };
        let exe = exe.to_string_lossy().into_owned();
        // An MSIX package (Microsoft Store, sideloaded) lives here.
        if exe.to_ascii_lowercase().contains("\\windowsapps\\") {
            return;
        }
        let command = format!("\"{exe}\" \"%1\"");
        for scheme in SCHEMES {
            let key = format!(r"HKCU\Software\Classes\{scheme}");
            let open = format!(r"{key}\shell\open\command");
            let current = reg(&["query", &open, "/ve"])
                .map(|out| String::from_utf8_lossy(&out.stdout).into_owned())
                .unwrap_or_default();
            if current.contains(&command) {
                continue;
            }
            reg(&["add", &key, "/ve", "/d", "URL:Voltrus Tools", "/f"]);
            reg(&["add", &key, "/v", "URL Protocol", "/d", "", "/f"]);
            reg(&[
                "add",
                &format!(r"{key}\DefaultIcon"),
                "/ve",
                "/d",
                &format!("\"{exe}\",0"),
                "/f",
            ]);
            reg(&["add", &open, "/ve", "/d", &command, "/f"]);
        }
    }
}

#[cfg(target_os = "linux")]
mod socket {
    //! The Unix socket `$XDG_RUNTIME_DIR/id.voltrus.tools.sock`. That folder
    //! belongs to the signed-in user alone (mode 0700), so nobody else can
    //! reach the socket or put one in its place. Without it every launch
    //! runs on its own.

    use std::io::{self, Read as _, Write as _};
    use std::os::unix::net::{UnixListener, UnixStream};
    use std::path::{Path, PathBuf};
    use std::time::Duration;

    use super::{Instance, MAX_URL, decode, deliver, encode};

    /// The most one launch may send.
    const MAX_MESSAGE: u64 = 4 * MAX_URL as u64;

    fn socket_path() -> Option<PathBuf> {
        std::env::var_os("XDG_RUNTIME_DIR")
            .filter(|dir| !dir.is_empty())
            .map(|dir| PathBuf::from(dir).join("id.voltrus.tools.sock"))
    }

    pub(super) fn claim(urls: &[String]) -> Instance {
        let Some(path) = socket_path() else {
            return Instance::First;
        };
        claim_at(&path, urls, deliver)
    }

    /// `claim` at `path`, handing later launches to `sink`.
    pub(super) fn claim_at(path: &Path, urls: &[String], sink: fn(Vec<String>)) -> Instance {
        for _ in 0..20 {
            if forward(path, urls).is_ok() {
                return Instance::Forwarded;
            }
            match UnixListener::bind(path) {
                Ok(listener) => {
                    if serve(listener, sink).is_ok() {
                        return Instance::First;
                    }
                }
                // A socket nobody answers on: left by an instance that
                // crashed. Clear it and try again.
                Err(error) if error.kind() == io::ErrorKind::AddrInUse => {
                    if UnixStream::connect(path).is_err() {
                        let _ = std::fs::remove_file(path);
                        continue;
                    }
                }
                Err(_) => {}
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        // Neither worked: run anyway rather than refuse to start.
        eprintln!("voltrus-tools: could not reach or start the single-instance socket");
        Instance::First
    }

    /// Send this launch to the instance listening on `path`.
    fn forward(path: &Path, urls: &[String]) -> io::Result<()> {
        let mut stream = UnixStream::connect(path)?;
        stream.set_write_timeout(Some(Duration::from_secs(2)))?;
        stream.write_all(encode(urls).as_bytes())?;
        stream.flush()?;
        stream.shutdown(std::net::Shutdown::Write)
    }

    /// Listen on a thread of its own for the life of the app.
    fn serve(listener: UnixListener, sink: fn(Vec<String>)) -> io::Result<()> {
        std::thread::Builder::new()
            .name("vt-instance".into())
            .spawn(move || {
                for stream in listener.incoming() {
                    let Ok(stream) = stream else { continue };
                    let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
                    let mut bytes = Vec::new();
                    if stream.take(MAX_MESSAGE).read_to_end(&mut bytes).is_ok() {
                        sink(decode(&String::from_utf8_lossy(&bytes)));
                    }
                }
            })
            .map(drop)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_deep_links_among_the_arguments() {
        let sign_in = format!(
            "{}://connect?code=c1&state=s",
            BUILD.app_scheme().to_ascii_uppercase()
        );
        let args = vec![
            "voltrus-tools.exe".to_owned(),
            "--demo".to_owned(),
            sign_in.clone(),
            "https://voltrus.id".to_owned(),
            format!("{}x://no", BUILD.app_scheme()),
            "voltrus-tools://open?v=1&project=p&point=x".to_owned(),
            "voltrus-toolsy://no".to_owned(),
        ];
        assert_eq!(
            urls_in(&args),
            vec![
                sign_in,
                "voltrus-tools://open?v=1&project=p&point=x".to_owned(),
            ]
        );
    }

    #[test]
    fn each_build_takes_its_own_sign_in_scheme() {
        let direct = "voltrus-voltrus-tools://connect?code=c&state=s".to_owned();
        let store = "voltrus-tools-mas://connect?code=c&state=s".to_owned();
        let found = urls_in(&[direct.clone(), store.clone()]);
        if cfg!(feature = "store") {
            assert_eq!(BUILD, Build::AppStore);
            assert_eq!(found, vec![store]);
        } else {
            assert_eq!(BUILD, Build::Direct);
            assert_eq!(found, vec![direct]);
        }
        // The account signs in on the scheme the links are read on.
        assert_eq!(BUILD.app_scheme(), vt_store::account::CALLBACK_SCHEME);
        assert_eq!(
            vt_store::account::REDIRECT_URI,
            format!("{}://connect", BUILD.app_scheme())
        );
    }

    #[test]
    fn a_message_round_trips_and_drops_other_lines() {
        let app = BUILD.app_scheme();
        let urls = vec![
            format!("{app}://connect?code=a"),
            format!("{app}://connect?code=b"),
        ];
        assert_eq!(decode(&encode(&urls)), urls);
        assert_eq!(decode(&encode(&[])), Vec::<String>::new());
        assert_eq!(
            decode(&format!(
                "file:///etc/passwd\r\n{app}:x\r\nvoltrus-tools:y\r\n"
            )),
            vec![format!("{app}:x"), "voltrus-tools:y".to_owned()]
        );
        let long = format!("{app}:{}", "a".repeat(MAX_URL));
        assert!(decode(&long).is_empty());
    }

    /// Linux: the first launch listens, a second one hands its links over;
    /// a socket left by a crashed instance is taken over.
    #[cfg(target_os = "linux")]
    #[test]
    fn a_second_linux_launch_hands_over() {
        use std::sync::Mutex;
        static GOT: Mutex<Vec<Vec<String>>> = Mutex::new(Vec::new());
        fn sink(urls: Vec<String>) {
            GOT.lock().unwrap().push(urls);
        }
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("id.voltrus.tools.sock");
        // A crashed instance's socket file: nobody listens on it.
        drop(std::os::unix::net::UnixListener::bind(&path).unwrap());
        assert!(path.exists());
        assert_eq!(socket::claim_at(&path, &[], sink), Instance::First);
        let link = format!("{}://connect?code=linux", BUILD.app_scheme());
        assert_eq!(
            socket::claim_at(&path, std::slice::from_ref(&link), sink),
            Instance::Forwarded
        );
        for _ in 0..100 {
            if !GOT.lock().unwrap().is_empty() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        assert_eq!(*GOT.lock().unwrap(), vec![vec![link]]);
    }

    #[test]
    fn queued_launches_wait_for_the_window() {
        deliver(vec!["voltrus-voltrus-tools://connect".to_owned()]);
        deliver(Vec::new());
        let receiver = receiver();
        assert_eq!(
            receiver.try_recv().ok(),
            Some(vec!["voltrus-voltrus-tools://connect".to_owned()])
        );
        assert_eq!(receiver.try_recv().ok(), Some(Vec::new()));
    }
}
