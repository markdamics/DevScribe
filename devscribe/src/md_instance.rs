//! Single-instance hand-off for the Markdown Notes window: every `.md` file
//! the desktop opens (`devscribe-notes notes.md`, a double-click) should land as a
//! tab in the *one* running Notes window rather than a window per file.
//!
//! The first Notes process binds a Unix socket (`socket_path`) and listens
//! on it (`listen`, driven as an iced subscription — see
//! `state::subscription`). Every later launch connects first
//! (`try_hand_off`), writes its paths one per line, waits for `ok`, and
//! exits before iced ever starts. An empty payload just asks the running
//! window to come to the front.
//!
//! Unix only: elsewhere `try_hand_off` always reports "no instance," so
//! every launch simply opens its own window.

use std::path::{Path, PathBuf};

/// Where the running Notes window listens: `$XDG_RUNTIME_DIR` (per-user,
/// tmpfs, cleaned on logout) when set, else a per-user name in the temp dir.
pub fn socket_path() -> PathBuf {
    if let Some(dir) = std::env::var_os("XDG_RUNTIME_DIR").filter(|d| !d.is_empty()) {
        return PathBuf::from(dir).join("devscribe-notes.sock");
    }
    let user = std::env::var("USER").unwrap_or_else(|_| "user".into());
    std::env::temp_dir().join(format!("devscribe-notes-{user}.sock"))
}

/// The wire format: one absolute path per line.
pub fn encode(paths: &[PathBuf]) -> String {
    let mut out = String::new();
    for path in paths {
        out.push_str(&path.to_string_lossy());
        out.push('\n');
    }
    out
}

pub fn decode(payload: &str) -> Vec<PathBuf> {
    payload.lines().map(str::trim).filter(|l| !l.is_empty()).map(PathBuf::from).collect()
}

/// Sends `paths` to an already-running Notes window at `socket`. `true` when
/// one answered — the caller should then exit without opening a window.
#[cfg(unix)]
pub fn try_hand_off(socket: &Path, paths: &[PathBuf]) -> bool {
    use std::io::{Read, Write};
    use std::os::unix::net::UnixStream;
    use std::time::Duration;

    let Ok(mut stream) = UnixStream::connect(socket) else { return false };
    let _ = stream.set_read_timeout(Some(Duration::from_secs(3)));
    if stream.write_all(encode(paths).as_bytes()).is_err() {
        return false;
    }
    let _ = stream.shutdown(std::net::Shutdown::Write);
    let mut reply = String::new();
    stream.read_to_string(&mut reply).is_ok() && reply.trim() == "ok"
}

#[cfg(not(unix))]
pub fn try_hand_off(_socket: &Path, _paths: &[PathBuf]) -> bool {
    false
}

/// Binds `socket` for this process, clearing a stale file left by a crashed
/// instance (one nobody answers on). `None` if another live instance owns
/// it, or binding fails for any other reason — the caller then just runs
/// without single-instance behavior.
#[cfg(unix)]
pub fn bind(socket: &Path) -> Option<std::os::unix::net::UnixListener> {
    use std::os::unix::net::{UnixListener, UnixStream};
    match UnixListener::bind(socket) {
        Ok(listener) => Some(listener),
        Err(err) if err.kind() == std::io::ErrorKind::AddrInUse => {
            if UnixStream::connect(socket).is_ok() {
                return None;
            }
            let _ = std::fs::remove_file(socket);
            UnixListener::bind(socket).ok()
        }
        Err(err) => {
            crate::logging::error(format!("notes: couldn't bind {}: {err}", socket.display()));
            None
        }
    }
}

/// Reads one client's request and acknowledges it.
#[cfg(unix)]
fn serve(mut stream: std::os::unix::net::UnixStream) -> Vec<PathBuf> {
    use std::io::{Read, Write};
    let _ = stream.set_read_timeout(Some(std::time::Duration::from_secs(3)));
    let mut payload = String::new();
    let _ = stream.read_to_string(&mut payload);
    let _ = stream.write_all(b"ok\n");
    decode(&payload)
}

/// Accepts hand-offs on `socket` for the life of the subscription, yielding
/// each request's paths (possibly empty — "just focus"). The listener
/// itself runs on its own OS thread, as `claude_agent`'s permission socket
/// does, and feeds an unbounded channel this stream drains.
#[cfg(unix)]
#[allow(clippy::ptr_arg)] // `Subscription::run_with` hands over the key as stored
pub fn listen(socket: &PathBuf) -> impl iced::futures::Stream<Item = Vec<PathBuf>> + use<> {
    use iced::futures::{SinkExt, StreamExt};
    let socket = socket.clone();
    iced::stream::channel(16, async move |mut output| {
        let Some(listener) = bind(&socket) else { return };
        let (tx, mut rx) = iced::futures::channel::mpsc::unbounded();
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(stream) = stream else { continue };
                if tx.unbounded_send(serve(stream)).is_err() {
                    break;
                }
            }
        });
        while let Some(paths) = rx.next().await {
            if output.send(paths).await.is_err() {
                break;
            }
        }
    })
}

#[cfg(not(unix))]
pub fn listen(_socket: &PathBuf) -> impl iced::futures::Stream<Item = Vec<PathBuf>> + use<> {
    iced::futures::stream::empty()
}

/// Removes the socket file on exit, so the next launch doesn't have to
/// probe a dead one first.
pub fn cleanup() {
    let _ = std::fs::remove_file(socket_path());
}

#[cfg(test)]
#[path = "tests/md_instance.rs"]
mod tests;
