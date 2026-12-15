//! Opening a path in the OS's default app (folders in the file manager,
//! images in the image viewer) so that the app's window actually comes to
//! the front.
//!
//! A bare `xdg-open` isn't enough on Wayland. Many file managers are
//! single-instance: Dolphin with "open externally called folders in new
//! tabs", Nautilus, Nemo. They pass the folder to the window that's already
//! open and exit straight away. That window can then raise itself only with
//! an **xdg-activation token** from the app that launched it. Without one
//! the compositor (Hyprland, KWin, Mutter) won't steal focus, so the folder
//! opens as a tab in a window on some other workspace and clicking the
//! button seems to do nothing.
//!
//! So on Wayland we ask the compositor for a token tied to *our* focused
//! surface ([`activation_token`]) and pass it to `xdg-open` through
//! `XDG_ACTIVATION_TOKEN`, the variable xdg-utils, Qt/KDE and GTK apps read
//! ([`open_with_token`]). On X11, macOS and Windows the token is `None` and
//! this works like plain `opener::open`.
//!
//! **Hyprland** (0.57+) goes a step further: a token can only *focus* a
//! window if it carries the serial of the input event behind it, and iced
//! doesn't expose that serial. A token without one still marks the target
//! window urgent. So under Hyprland we also watch its event socket for a
//! few seconds after launching and focus the first window that goes urgent
//! ([`hyprland`]). Without a token nothing goes urgent, so both halves are
//! needed.

use std::path::Path;

/// Asks the compositor for an xdg-activation token for `window` (as handed
/// to an `iced::window::run` closure). `None` off Wayland, if the
/// compositor lacks `xdg_activation_v1`, or if it doesn't answer.
pub fn activation_token(window: &dyn iced::window::Window, app_id: &str) -> Option<String> {
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        wayland::request_token(window, app_id)
    }
    #[cfg(not(all(unix, not(target_os = "macos"))))]
    {
        let _ = (window, app_id);
        None
    }
}

/// Opens `path` with the OS default handler, passing `token` (from
/// [`activation_token`]) on so the handler's window can take focus.
pub fn open_with_token(path: &Path, token: Option<String>) -> Result<(), String> {
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        use std::process::{Command, Stdio};
        let mut cmd = Command::new("xdg-open");
        cmd.arg(path).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
        // Don't let a token we were launched with (already used up) leak into
        // the child.
        match &token {
            Some(token) => cmd.env("XDG_ACTIVATION_TOKEN", token),
            None => cmd.env_remove("XDG_ACTIVATION_TOKEN"),
        };
        // Subscribe *before* spawning so a fast handler's urgent event can't
        // arrive before we're listening.
        let urgent_watch = token.as_ref().and_then(|_| hyprland::EventSocket::connect());
        match cmd.spawn() {
            Ok(mut child) => {
                std::thread::spawn(move || {
                    if let Some(events) = urgent_watch {
                        events.focus_first_urgent(std::time::Duration::from_secs(4));
                    }
                    // Reap it so each click doesn't leave a zombie `xdg-open` behind.
                    let _ = child.wait();
                });
                Ok(())
            }
            // No system xdg-open: fall back to `opener`, which ships its own copy.
            Err(_) => opener::open(path).map_err(|err| err.to_string()),
        }
    }
    #[cfg(not(all(unix, not(target_os = "macos"))))]
    {
        let _ = token;
        opener::open(path).map_err(|err| err.to_string())
    }
}

#[cfg(all(unix, not(target_os = "macos")))]
mod hyprland {
    //! Just enough of Hyprland's IPC (`.socket2.sock` events, `.socket.sock`
    //! requests) to focus the window our launch made urgent.

    use std::io::{BufRead, BufReader, Read, Write};
    use std::os::unix::net::UnixStream;
    use std::path::PathBuf;
    use std::time::{Duration, Instant};

    fn socket_path(name: &str) -> Option<PathBuf> {
        let signature = std::env::var_os("HYPRLAND_INSTANCE_SIGNATURE")?;
        let runtime = std::env::var_os("XDG_RUNTIME_DIR").map(PathBuf::from).unwrap_or_else(|| PathBuf::from("/tmp"));
        Some(runtime.join("hypr").join(signature).join(name))
    }

    pub struct EventSocket(BufReader<UnixStream>);

    impl EventSocket {
        /// `None` unless we're running under Hyprland.
        pub fn connect() -> Option<Self> {
            UnixStream::connect(socket_path(".socket2.sock")?).ok().map(|s| Self(BufReader::new(s)))
        }

        /// Waits up to `timeout` for an `urgent>>ADDRESS` event and focuses
        /// that window. Gives up quietly if nothing goes urgent, which is
        /// normal when the handler opened a new window and Hyprland focused
        /// it anyway.
        pub fn focus_first_urgent(mut self, timeout: Duration) {
            let deadline = Instant::now() + timeout;
            let mut line = String::new();
            loop {
                let remaining = deadline.saturating_duration_since(Instant::now());
                if remaining.is_zero() || self.0.get_ref().set_read_timeout(Some(remaining)).is_err() {
                    return;
                }
                line.clear();
                match self.0.read_line(&mut line) {
                    Ok(0) | Err(_) => return,
                    Ok(_) => {
                        if let Some(address) = parse_urgent(&line) {
                            focus_window(address);
                            return;
                        }
                    }
                }
            }
        }
    }

    /// The window address from an `urgent>>ADDRESS` event line, if it is one.
    pub fn parse_urgent(line: &str) -> Option<&str> {
        let address = line.trim_end().strip_prefix("urgent>>")?;
        (!address.is_empty() && address.bytes().all(|b| b.is_ascii_hexdigit())).then_some(address)
    }

    /// The dispatch requests to try, in order: the classic hyprlang syntax,
    /// then the Lua one that Lua-configured Hyprland (0.57+) expects.
    pub fn focus_requests(address: &str) -> [String; 2] {
        [
            format!("dispatch focuswindow address:0x{address}"),
            format!("dispatch hl.dsp.focus({{ window = \"address:0x{address}\" }})"),
        ]
    }

    fn focus_window(address: &str) {
        let Some(path) = socket_path(".socket.sock") else { return };
        for request in focus_requests(address) {
            let Ok(mut socket) = UnixStream::connect(&path) else { return };
            let _ = socket.set_read_timeout(Some(Duration::from_secs(1)));
            if socket.write_all(request.as_bytes()).is_err() {
                return;
            }
            let mut reply = String::new();
            let _ = socket.read_to_string(&mut reply);
            if reply.trim() == "ok" {
                return;
            }
        }
    }
}

#[cfg(all(unix, not(target_os = "macos")))]
mod wayland {
    use raw_window_handle::{RawDisplayHandle, RawWindowHandle};
    use wayland_backend::client::{Backend, ObjectId};
    use wayland_client::globals::{GlobalListContents, registry_queue_init};
    use wayland_client::protocol::{wl_registry, wl_surface::WlSurface};
    use wayland_client::{Connection, Dispatch, Proxy, QueueHandle};
    use wayland_protocols::xdg::activation::v1::client::xdg_activation_token_v1::{self, XdgActivationTokenV1};
    use wayland_protocols::xdg::activation::v1::client::xdg_activation_v1::XdgActivationV1;

    #[derive(Default)]
    struct TokenState {
        token: Option<String>,
    }

    impl Dispatch<wl_registry::WlRegistry, GlobalListContents> for TokenState {
        fn event(_: &mut Self, _: &wl_registry::WlRegistry, _: wl_registry::Event, _: &GlobalListContents, _: &Connection, _: &QueueHandle<Self>) {}
    }

    impl Dispatch<XdgActivationV1, ()> for TokenState {
        fn event(_: &mut Self, _: &XdgActivationV1, _: <XdgActivationV1 as Proxy>::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {}
    }

    impl Dispatch<XdgActivationTokenV1, ()> for TokenState {
        fn event(state: &mut Self, _: &XdgActivationTokenV1, event: xdg_activation_token_v1::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {
            if let xdg_activation_token_v1::Event::Done { token } = event {
                state.token = Some(token);
            }
        }
    }

    pub fn request_token(window: &dyn iced::window::Window, app_id: &str) -> Option<String> {
        let RawDisplayHandle::Wayland(display) = window.display_handle().ok()?.as_raw() else {
            return None;
        };
        let RawWindowHandle::Wayland(surface) = window.window_handle().ok()?.as_raw() else {
            return None;
        };

        // SAFETY: winit owns the `wl_display`, and it outlives this call,
        // which runs synchronously inside `iced::window::run` on the event
        // loop thread. Everything below uses its own event queue, so winit's
        // queue isn't touched.
        let backend = unsafe { Backend::from_foreign_display(display.display.as_ptr().cast()) };
        let conn = Connection::from_backend(backend);
        let (globals, mut queue) = registry_queue_init::<TokenState>(&conn).ok()?;
        let qh = queue.handle();
        let activation: XdgActivationV1 = globals.bind(&qh, 1..=1, ()).ok()?;

        // SAFETY: the pointer is winit's live `wl_surface` for this window.
        // A foreign proxy doesn't own it, so dropping it destroys nothing.
        let surface_id = unsafe { ObjectId::from_ptr(WlSurface::interface(), surface.surface.as_ptr().cast()) }.ok()?;
        let surface = WlSurface::from_id(&conn, surface_id).ok()?;

        let token = activation.get_activation_token(&qh, ());
        token.set_surface(&surface);
        token.set_app_id(app_id.to_string());
        token.commit();

        // Compositors answer `commit` with `done` right away. Each roundtrip
        // waits for everything sent so far, so two is plenty and the UI
        // thread can't hang on a compositor that never replies.
        let mut state = TokenState::default();
        for _ in 0..2 {
            if state.token.is_some() || queue.roundtrip(&mut state).is_err() {
                break;
            }
        }
        token.destroy();
        activation.destroy();
        let _ = conn.flush();
        state.token
    }
}

#[cfg(all(test, unix, not(target_os = "macos")))]
mod tests {
    use super::hyprland::{focus_requests, parse_urgent};

    #[test]
    fn parses_only_urgent_events() {
        assert_eq!(parse_urgent("urgent>>562e3322aec0\n"), Some("562e3322aec0"));
        assert_eq!(parse_urgent("activewindow>>dolphin,Dolphin\n"), None);
        assert_eq!(parse_urgent("urgent>>\n"), None);
        assert_eq!(parse_urgent("urgent>>562e; rm\n"), None);
    }

    #[test]
    fn focus_requests_cover_both_config_syntaxes() {
        let [classic, lua] = focus_requests("abc123");
        assert_eq!(classic, "dispatch focuswindow address:0xabc123");
        assert_eq!(lua, r#"dispatch hl.dsp.focus({ window = "address:0xabc123" })"#);
    }
}
