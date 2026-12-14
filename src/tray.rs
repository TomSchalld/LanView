//! Menu-bar UI (tao event loop + tray-icon). Must run on the main thread.

use std::{
    path::PathBuf,
    process::{Command, Stdio},
    sync::{Arc, Mutex},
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

use crate::auth::Auth;

unsafe extern "C" {
    fn CGPreflightScreenCaptureAccess() -> bool;
}

const HELP_HTML: &str = include_str!("help.html");
const SETTINGS_ACCESSIBILITY: &str = "x-apple.systempreferences:com.apple.preference.security?Privacy_Accessibility";
const SETTINGS_SCREEN: &str = "x-apple.systempreferences:com.apple.preference.security?Privacy_ScreenCapture";

/// Shared with the server thread: `Some(msg)` once the server has stopped with an error.
pub type ServerStatus = Arc<Mutex<Option<String>>>;

pub fn run(auth: Arc<Auth>, port: u16, data_dir: PathBuf, has_ca: bool, status: ServerStatus) -> ! {
    let mut event_loop = EventLoopBuilder::new().build();
    event_loop.set_activation_policy(ActivationPolicy::Accessory); // no Dock icon

    let menu = Menu::new();
    let m_status = MenuItem::new(format!("Listening on port {port}"), false, None);
    let m_pin = MenuItem::new("Pairing PIN: ……", false, None);
    let m_copy = MenuItem::new("Copy PIN", true, None);
    let m_new = MenuItem::new("Generate new PIN", true, None);
    let m_acc = MenuItem::new("Accessibility", true, None);
    let m_scr = MenuItem::new("Screen Recording", true, None);
    let m_dir = MenuItem::new("Open data folder", has_ca, None);
    let m_help = MenuItem::new("Help", true, None);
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
        &m_acc,
        &m_scr,
        &PredefinedMenuItem::separator(),
        &m_dir,
        &m_help,
        &about,
        &PredefinedMenuItem::separator(),
        &m_quit,
    ])
    .expect("menu");

    let (id_copy, id_new, id_acc, id_scr, id_dir, id_help, id_quit) =
        (m_copy.id().clone(), m_new.id().clone(), m_acc.id().clone(), m_scr.id().clone(), m_dir.id().clone(), m_help.id().clone(), m_quit.id().clone());

    let auth2 = auth.clone();
    let mut tray = None;
    let mut pin = String::new();
    let refresh = move |pin: &mut String| {
        *pin = auth.current_pin().0;
        m_pin.set_text(format!("Pairing PIN: {pin}"));
        let acc = crate::input::accessibility_trusted();
        let scr = unsafe { CGPreflightScreenCaptureAccess() };
        m_acc.set_text(format!("{} Accessibility (input){}", mark(acc), if acc { "" } else { " — click to grant" }));
        m_scr.set_text(format!("{} Screen Recording{}", mark(scr), if scr { "" } else { " — click to grant" }));
        if let Some(e) = status.lock().unwrap().as_ref() {
            m_status.set_text(format!("Server stopped: {e}"));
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
                        .with_icon_templated(icon())
                        .with_tooltip("LanView")
                        .build()
                        .expect("tray icon"),
                );
                refresh(&mut pin);
            }
            Event::NewEvents(StartCause::ResumeTimeReached { .. }) => refresh(&mut pin),
            _ => {}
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
            } else if ev.id == id_acc {
                open(SETTINGS_ACCESSIBILITY);
            } else if ev.id == id_scr {
                open(SETTINGS_SCREEN);
            } else if ev.id == id_dir {
                open(&data_dir.to_string_lossy());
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
fn icon() -> Icon {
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
    Icon::from_rgba(px, N, N).expect("icon")
}
