//! Menu-bar UI (tao event loop + tray-icon). Must run on the main thread.

use std::{
    path::PathBuf,
    process::{Command, Stdio},
    sync::Arc,
    time::{Duration, Instant},
};

use tao::{
    event::{Event, StartCause},
    event_loop::{ControlFlow, EventLoopBuilder},
    platform::macos::{ActivationPolicy, EventLoopExtMacOS},
};
use tray_icon::{
    Icon, TrayIconBuilder,
    menu::{AboutMetadata, Menu, MenuEvent, MenuItem, PredefinedMenuItem},
};

use crate::{auth::Auth, config::Config, server::Controller};

unsafe extern "C" {
    fn CGPreflightScreenCaptureAccess() -> bool;
}

const HELP_HTML: &str = include_str!("help.html");
const LICENSE_TXT: &str = include_str!("../LICENSE");
const NOTICES_TXT: &str = include_str!("../THIRD-PARTY-NOTICES.txt");
const SETTINGS_ACCESSIBILITY: &str = "x-apple.systempreferences:com.apple.preference.security?Privacy_Accessibility";
const SETTINGS_SCREEN: &str = "x-apple.systempreferences:com.apple.preference.security?Privacy_ScreenCapture";

/// `rt` is never read; it is moved in so the tokio runtime outlives the (never-returning) event loop.
pub fn run(auth: Arc<Auth>, ctl: Arc<Controller>, data_dir: PathBuf, has_ca: bool, port_locked: bool, rt: tokio::runtime::Runtime) -> ! {
    std::mem::forget(rt);
    let mut event_loop = EventLoopBuilder::new().build();
    event_loop.set_activation_policy(ActivationPolicy::Accessory); // no Dock icon

    let menu = Menu::new();
    let m_status = MenuItem::new("Starting…", false, None);
    let m_pin = MenuItem::new("Pairing PIN: ……", false, None);
    let m_copy = MenuItem::new("Copy PIN", true, None);
    let m_new = MenuItem::new("Generate new PIN", true, None);
    let m_pause = MenuItem::new("Pause sharing", true, None);
    let m_port = MenuItem::new(
        if port_locked { "Change port… (fixed by command line)" } else { "Change port…" },
        !port_locked,
        None,
    );
    let m_acc = MenuItem::new("Accessibility", true, None);
    let m_scr = MenuItem::new("Screen Recording", true, None);
    let m_dir = MenuItem::new("Open data folder", has_ca, None);
    let m_help = MenuItem::new("Help", true, None);
    let m_lic = MenuItem::new("Open-source licenses", true, None);
    let about = PredefinedMenuItem::about(
        Some("About LanView"),
        Some(AboutMetadata {
            name: Some("LanView".into()),
            version: Some(env!("CARGO_PKG_VERSION").into()),
            comments: Some("View and control this Mac from a browser on your local network.".into()),
            ..Default::default()
        }),
    );
    let m_quit = MenuItem::new("Quit", true, None);
    menu.append_items(&[
        &m_status,
        &PredefinedMenuItem::separator(),
        &m_pin,
        &m_copy,
        &m_new,
        &PredefinedMenuItem::separator(),
        &m_pause,
        &m_port,
        &PredefinedMenuItem::separator(),
        &m_acc,
        &m_scr,
        &PredefinedMenuItem::separator(),
        &m_dir,
        &m_help,
        &m_lic,
        &about,
        &PredefinedMenuItem::separator(),
        &m_quit,
    ])
    .expect("menu");

    let (id_pause, id_port, id_lic) = (m_pause.id().clone(), m_port.id().clone(), m_lic.id().clone());
    let (id_copy, id_new, id_acc, id_scr, id_dir, id_help, id_quit) =
        (m_copy.id().clone(), m_new.id().clone(), m_acc.id().clone(), m_scr.id().clone(), m_dir.id().clone(), m_help.id().clone(), m_quit.id().clone());

    let auth2 = auth.clone();
    let ctl2 = ctl.clone();
    let mut shown_paused = false;
    let mut tray = None;
    let mut pin = String::new();
    let refresh = move |pin: &mut String| {
        *pin = auth.current_pin().0;
        m_pin.set_text(format!("Pairing PIN: {pin}"));
        let acc = crate::input::accessibility_trusted();
        let scr = unsafe { CGPreflightScreenCaptureAccess() };
        m_acc.set_text(format!("{} Accessibility (input){}", mark(acc), if acc { "" } else { " — click to grant" }));
        m_scr.set_text(format!("{} Screen Recording{}", mark(scr), if scr { "" } else { " — click to grant" }));
        match (ctl.listening_port(), ctl.error()) {
            (Some(p), _) => {
                m_status.set_text(format!("Listening on port {p}"));
                m_pause.set_text("Pause sharing");
            }
            (None, Some(e)) => {
                m_status.set_text(format!("Not listening: {e}"));
                m_pause.set_text("Resume sharing");
            }
            (None, None) => {
                m_status.set_text("Paused — not listening");
                m_pause.set_text("Resume sharing");
            }
        }
    };

    event_loop.run(move |event, _, flow| {
        *flow = ControlFlow::WaitUntil(Instant::now() + Duration::from_secs(1));
        match event {
            // The tray icon must be created once the loop is running.
            Event::NewEvents(StartCause::Init) => {
                tray = Some(
                    TrayIconBuilder::new()
                        .with_menu(Box::new(menu.clone()))
                        .with_icon_templated(icon(false))
                        .with_tooltip("LanView")
                        .build()
                        .expect("tray icon"),
                );
                refresh(&mut pin);
            }
            Event::NewEvents(StartCause::ResumeTimeReached { .. }) => refresh(&mut pin),
            _ => {}
        }
        let paused = ctl2.listening_port().is_none();
        if paused != shown_paused {
            if let Some(t) = &tray {
                let _ = t.set_icon_templated(Some(icon(paused)));
                shown_paused = paused;
            }
        }
        while let Ok(ev) = MenuEvent::receiver().try_recv() {
            if ev.id == id_quit {
                tray.take();
                *flow = ControlFlow::Exit;
            } else if ev.id == id_copy {
                copy_to_clipboard(&pin);
            } else if ev.id == id_new {
                auth2.rotate_pin();
                refresh(&mut pin);
            } else if ev.id == id_pause {
                if ctl2.listening_port().is_some() {
                    ctl2.pause();
                } else if let Err(e) = ctl2.resume() {
                    let msg = format!("{e:#}");
                    std::thread::spawn(move || alert("Cannot resume sharing", &msg));
                }
                refresh(&mut pin);
            } else if ev.id == id_port {
                let (c, d) = (ctl2.clone(), data_dir.clone());
                std::thread::spawn(move || change_port(&c, &d));
            } else if ev.id == id_acc {
                open(SETTINGS_ACCESSIBILITY);
            } else if ev.id == id_scr {
                open(SETTINGS_SCREEN);
            } else if ev.id == id_dir {
                open(&data_dir.to_string_lossy());
            } else if ev.id == id_lic {
                // LanView's own licence followed by the bundled third-party notices, as one text file.
                let f = data_dir.join("licenses.txt");
                let text = format!("{LICENSE_TXT}\n\n{}\n\n{NOTICES_TXT}", "=".repeat(78));
                if std::fs::create_dir_all(&data_dir).is_ok() && std::fs::write(&f, text).is_ok() {
                    open(&f.to_string_lossy());
                }
            } else if ev.id == id_help {
                // Written to the user's own data dir (not a shared temp path), then opened in the browser.
                let f = data_dir.join("help.html");
                if std::fs::create_dir_all(&data_dir).is_ok() && std::fs::write(&f, HELP_HTML).is_ok() {
                    open(&f.to_string_lossy());
                }
            }
        }
    })
}

/// Ask for a port with a standard macOS dialog, then move the listener (ends any active session).
fn change_port(ctl: &Arc<Controller>, data_dir: &std::path::Path) {
    let cur = ctl.listening_port().map(|p| p.to_string()).unwrap_or_default();
    let Some(text) = ask("Port to listen on (1024–65535). Any connected viewer is disconnected.", &cur) else {
        return;
    };
    let port = match text.trim().parse::<u16>() {
        Ok(p) if p >= 1024 => p,
        _ => return alert("Invalid port", "Enter a number between 1024 and 65535."),
    };
    if let Err(e) = ctl.set_port(port) {
        return alert("Cannot change port", &format!("{e:#}"));
    }
    if let Err(e) = Config::save_port(data_dir, port) {
        alert("Port changed, but not saved", &format!("{e:#}"));
    }
}

/// Text prompt; `None` if cancelled. Values travel as argv, never spliced into the script.
fn ask(prompt: &str, default: &str) -> Option<String> {
    let out = Command::new("/usr/bin/osascript")
        .args([
            "-e", "on run argv",
            "-e", "text returned of (display dialog (item 1 of argv) default answer (item 2 of argv) with title \"LanView\" buttons {\"Cancel\", \"OK\"} default button \"OK\")",
            "-e", "end run",
            prompt, default,
        ])
        .output()
        .ok()?;
    out.status.success().then(|| String::from_utf8_lossy(&out.stdout).trim_end().to_string())
}

fn alert(title: &str, msg: &str) {
    let _ = Command::new("/usr/bin/osascript")
        .args([
            "-e", "on run argv",
            "-e", "display dialog (item 2 of argv) with title (item 1 of argv) buttons {\"OK\"} default button \"OK\" with icon caution",
            "-e", "end run",
            title, msg,
        ])
        .output();
}

fn mark(ok: bool) -> &'static str {
    if ok { "✓" } else { "✗" }
}

fn open(target: &str) {
    let _ = Command::new("/usr/bin/open").arg(target).status();
}

fn copy_to_clipboard(text: &str) {
    use std::io::Write;
    if let Ok(mut c) = Command::new("/usr/bin/pbcopy").stdin(Stdio::piped()).spawn() {
        if let Some(mut si) = c.stdin.take() {
            let _ = si.write_all(text.as_bytes());
        }
        let _ = c.wait();
    }
}

/// A 44×44 monitor glyph, black on transparent (macOS tints template icons).
fn icon(paused: bool) -> Icon {
    const N: u32 = 44;
    let mut px = vec![0u8; (N * N * 4) as usize];
    let mut set = |x0: u32, y0: u32, x1: u32, y1: u32| {
        for y in y0..y1 {
            for x in x0..x1 {
                let i = ((y * N + x) * 4) as usize;
                px[i + 3] = 255;
            }
        }
    };
    // screen frame (4 px border)
    set(5, 8, 39, 12);
    set(5, 28, 39, 32);
    set(5, 8, 9, 32);
    set(35, 8, 39, 32);
    // stand and base
    set(19, 32, 25, 36);
    set(13, 36, 31, 39);
    if paused {
        // Clear a gap around a diagonal bar, so the glyph reads as "off".
        for y in 0..N {
            for x in 0..N {
                let d = (x as i32 - y as i32 - 2).abs();
                let i = ((y * N + x) * 4 + 3) as usize;
                if d < 6 {
                    px[i] = 0;
                }
                if d < 3 && (4..40).contains(&x) && (4..40).contains(&y) {
                    px[i] = 255;
                }
            }
        }
    }
    Icon::from_rgba(px, N, N).expect("icon")
}
