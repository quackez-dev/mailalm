//! MailALM desktop app.
//!
//! IMAP, Outlook (Graph) and Gmail accounts: reading, sending, folders, the local cache, search in
//! the cache, changes made offline, and attachments (reviewed one by one before anything is done
//! with them; attached to messages sent). The calendars, reminders, invitations, tasks and
//! contacts of every account (phase 6). Writing in rich text with signatures, templates, quick
//! replies, drafts on the server, undo send, scheduled send and Antidote; HTML messages shown
//! formatted, their links checked and their pictures from the internet blocked (phase 7). The
//! search with its scope and its search folders, the rules, snooze and follow-ups (phase 8); the
//! MCP access with its confirmations and assisted triage (phase 9); import and export, and the
//! mail kept on this PC only (phase 10).
#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

mod accounts;
mod agenda;
mod antidote_ui;
mod app_icon;
mod attachments;
mod autocomplete;
mod calendar;
mod compose;
mod contacts;
mod drag;
mod event_window;
mod file_kind;
mod fonts;
mod i18n;
mod icons;
mod instance;
mod journal;
mod invitation;
mod later;
mod links;
mod local;
mod mailbox;
mod mcp;
mod mcp_confirm;
mod pictures;
mod preview;
mod reading;
mod reminders;
mod rule_form;
mod search;
mod send_queue;
mod senders;
mod settings;
mod signatures;
mod svg;
mod tasks;
mod theme;
mod time;
mod tray;
mod ui;
mod window;
mod zones;

fn main() -> eframe::Result {
    // Started by Windows as the user signs in (Settings, Notifications): in the notification
    // area, without the window (`tray.rs`).
    let in_tray = std::env::args_os().skip(1).any(|a| a == tray::TRAY_ARG);
    // The journal on this PC (`journal.rs`): starts, ends, warnings, errors and panics.
    journal::start(in_tray);
    // One MailALM at a time: one started while another runs brings that one to the front, unless
    // it was started in the notification area.
    let instance = match instance::start(!in_tray) {
        instance::Start::First(instance) => instance,
        instance::Start::Other => return Ok(()),
    };
    let viewport = egui::ViewportBuilder::default()
        .with_title("MailALM")
        .with_app_id("mailalm")
        .with_inner_size([1440.0, 900.0])
        .with_min_inner_size([960.0, 600.0])
        // MailALM draws its own title bar (the design's grey bar with the window buttons).
        .with_decorations(false)
        // The taskbar's icon (the same on every MailALM window).
        .with_icon(app_icon::icon());
    // eframe shows the window after its first frame whatever the builder says; the app hides it
    // in that same pass (`ui/tray.rs`). Not active, it does not take the focus meanwhile (winit
    // shows it with SW_SHOWNOACTIVATE the first time).
    let viewport = if in_tray { viewport.with_active(false) } else { viewport };
    let options = eframe::NativeOptions { viewport, wgpu_options: wgpu_options(), ..Default::default() };
    // The rich-text editor's toolbar draws the app's icons.
    mailalm_compose::set_toolbar_look(compose::toolbar_look());
    // The search's `before:` and `after:` days start at midnight here, not in UTC.
    mailalm_model::query::set_local_zone(Box::new(zones::TzRules));
    // The theme chosen in the settings is applied by the app as it starts.
    // The lock is held until `run_native` returns, as MailALM ends.
    let result = eframe::run_native(
        "MailALM",
        options,
        Box::new(|cc| {
            if let Some(render) = &cc.wgpu_render_state {
                let info = render.adapter.get_info();
                log::info!("drawing with {:?} on {} ({} {})", info.backend, info.name, info.driver, info.driver_info);
            }
            instance.watch(&cc.egui_ctx);
            Ok(Box::new(ui::MailApp::new(&cc.egui_ctx, in_tray)))
        }),
    );
    journal::end(&result);
    result
}

/// How MailALM draws: on Windows, Direct3D 12 only.
///
/// egui-wgpu's default also allows OpenGL, and on the user's PC (AMD graphics) wgpu drew with
/// AMD's OpenGL driver: MailALM crashed twice on 2026-12-09 inside it (`atio6axx.dll`, the driver
/// ending the process, after hours of running). Direct3D 12 is on every Windows 10 and 11 (with
/// Microsoft's software adapter when no graphics card offers it). `WGPU_BACKEND` (e.g. `gl`) still
/// chooses another one, for a test.
fn wgpu_options() -> eframe::egui_wgpu::WgpuConfiguration {
    let mut options = eframe::egui_wgpu::WgpuConfiguration::default();
    if cfg!(windows)
        && let eframe::egui_wgpu::WgpuSetup::CreateNew(setup) = &mut options.wgpu_setup
    {
        setup.instance_descriptor.backends = eframe::wgpu::Backends::from_env().unwrap_or(eframe::wgpu::Backends::DX12);
    }
    options
}
