//! Deep links (`voltrus-voltrus-tools:` and `voltrus-tools:` URLs, see
//! `vt_app_core::links`) and, on Windows, one running instance per user.
//!
//! Windows opens a deep link, such as the Voltrus sign-in redirect or "Open
//! in Voltrus Tools" from Voltrus Commissioning, by starting the app with the
//! URL as its argument: through the MSIX manifest's `windows.protocol`
//! extensions, or through the registry keys of the unpackaged exe (see
//! `packaging/windows/README.md`). Linux does the same for a launcher that
//! registers the `x-scheme-handler` types and passes `%u` (no Linux package
//! ships one yet). A second
//! launch hands its URLs to the running instance over a named pipe and
//! exits, so the redirect reaches the window that started the sign-in and
//! two instances never write the same workspace file. The running instance
//! brings its window forward and passes the URLs on ([`receiver`]); an empty
//! batch is a plain second launch.

use std::sync::OnceLock;

use async_channel::{Receiver, Sender};

use vt_app_core::links::SCHEMES;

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

/// Windows: hand `urls` to the running instance if there is one, or become
/// the one that receives later launches. Elsewhere every launch runs.
pub fn single_instance(urls: &[String]) -> Instance {
    #[cfg(windows)]
    {
        pipe::claim(urls)
    }
    #[cfg(not(windows))]
    {
        let _ = urls;
        Instance::First
    }
}

/// One launch's message on the pipe: its deep links, one per line.
#[cfg_attr(not(windows), allow(dead_code))]
fn encode(urls: &[String]) -> String {
    let mut message = String::new();
    for url in urls {
        message.push_str(url);
        message.push('\n');
    }
    message
}

/// The deep links in a message from the pipe; anything else is dropped.
#[cfg_attr(not(windows), allow(dead_code))]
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_deep_links_among_the_arguments() {
        let args = vec![
            "voltrus-tools.exe".to_owned(),
            "--demo".to_owned(),
            "VOLTRUS-voltrus-tools://connect?code=c1&state=s".to_owned(),
            "https://voltrus.id".to_owned(),
            "voltrus-voltrus-toolsx://no".to_owned(),
            "voltrus-tools://open?v=1&project=p&point=x".to_owned(),
            "voltrus-toolsy://no".to_owned(),
        ];
        assert_eq!(
            urls_in(&args),
            vec![
                "VOLTRUS-voltrus-tools://connect?code=c1&state=s".to_owned(),
                "voltrus-tools://open?v=1&project=p&point=x".to_owned(),
            ]
        );
    }

    #[test]
    fn a_message_round_trips_and_drops_other_lines() {
        let urls = vec![
            "voltrus-voltrus-tools://connect?code=a".to_owned(),
            "voltrus-voltrus-tools://connect?code=b".to_owned(),
        ];
        assert_eq!(decode(&encode(&urls)), urls);
        assert_eq!(decode(&encode(&[])), Vec::<String>::new());
        assert_eq!(
            decode("file:///etc/passwd\r\nvoltrus-voltrus-tools:x\r\nvoltrus-tools:y\r\n"),
            vec![
                "voltrus-voltrus-tools:x".to_owned(),
                "voltrus-tools:y".to_owned()
            ]
        );
        let long = format!("voltrus-voltrus-tools:{}", "a".repeat(MAX_URL));
        assert!(decode(&long).is_empty());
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
