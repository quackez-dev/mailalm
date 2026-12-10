//! MailALM's icon in Windows' notification area, and MailALM started with Windows there (the
//! user's choices, 2026-12-10).
//!
//! The icon is there for as long as MailALM runs. A click on it (Windows' usual single click,
//! `NIN_SELECT`, or Enter on it from the keyboard, `NIN_KEYSELECT`) shows the main window; a
//! right-click opens its menu: Open MailALM (the default item, in bold), New mail, Send and
//! receive all (F9), Quit MailALM. Closing the main window hides it there (`ui/quit.rs`); only
//! Quit MailALM ends MailALM. The tooltip says how many messages are unread (`ui/tray.rs`).
//!
//! The icon has a window of its own, on a thread of its own with its own message loop, rather than
//! a window of the main thread that winit's loop would dispatch to: the right-click menu
//! (`TrackPopupMenu`) runs a modal loop, which then holds this thread only, never the interface's,
//! and nothing here runs inside winit's or eframe's handling of an event. What the user asks is
//! queued and the interface woken (`Context::request_repaint_of`); `MailApp::logic` takes it,
//! which runs even while the main window is hidden or minimized.
//!
//! That window is a hidden top-level one, never shown, not a message-only one (`HWND_MESSAGE`):
//! only top-level windows receive what Windows broadcasts, "TaskbarCreated" when Explorer starts
//! again (the icon is then added again) and the end of the session (the icon is then removed, or
//! MailALM quits when an installer asks it to close).
//!
//! Starting with Windows is the `MailALM` value of the user's own Run key (no administrator
//! rights): `"<this mailalm.exe>" --tray`. Windows itself is the only record of it, read each time
//! the setting is shown and never copied in MailALM's settings: the switch then says what Windows
//! will do, even after a change in Windows' startup apps (Task Manager, Settings) or from another
//! copy of MailALM.
//!
//! This is the app's second module with `unsafe` code (Windows only), after `drag.rs`. It owns what
//! it creates: its window and the icon it loaded are destroyed once, by their own thread, and the
//! icon is taken out of the notification area before MailALM ends. Nothing it reads comes from a
//! message but the menu's position and the icon's own events.

use std::path::Path;

use egui::Context;

/// The argument Windows starts MailALM with as the user signs in: started in the notification
/// area, its window not shown.
pub const TRAY_ARG: &str = "--tray";

/// What the user asked through the icon.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(not(windows), allow(dead_code))]
pub enum Action {
    /// A click on the icon, or Open MailALM: the main window shown, in front.
    Show,
    NewMail,
    SyncAll,
    /// Quit MailALM, for real.
    Quit,
}

/// Whether Windows starts MailALM as the user signs in.
#[derive(Clone, Debug, PartialEq, Eq)]
#[cfg_attr(not(windows), allow(dead_code))]
pub enum Startup {
    Off,
    /// This copy of MailALM, in the notification area.
    On,
    /// Windows starts a MailALM from another place (another copy): its command.
    Elsewhere(String),
    /// The entry is there, but turned off in Windows' startup apps (Task Manager, Settings).
    TurnedOff,
}

/// The icon in the notification area; taken out of it when dropped.
pub struct Tray(system::Icon);

impl Tray {
    /// Puts the icon in the notification area. `None` where there is none (other systems), or
    /// when Windows refused its window: MailALM then closes with its window, as before.
    pub fn start(ctx: &Context) -> Option<Self> {
        system::Icon::start(ctx).map(Self)
    }

    /// What was asked through the icon since the last call.
    pub fn actions(&self) -> Vec<Action> {
        self.0.actions()
    }

    /// The icon's tooltip; Windows is told only when it changes.
    pub fn set_tip(&mut self, tip: &str) {
        self.0.set_tip(tip);
    }
}

/// Whether Windows starts MailALM as the user signs in, as Windows has it now.
pub fn startup() -> Startup {
    system::startup()
}

/// Asks Windows to start this MailALM as the user signs in, in the notification area, or not.
pub fn set_startup(on: bool) -> Result<(), String> {
    system::set_startup(on)
}

/// The command Windows runs: this program, quoted (its folder may have spaces), started in the
/// notification area.
#[cfg_attr(not(windows), allow(dead_code))]
fn startup_command(exe: &Path) -> String {
    format!("\"{}\" {TRAY_ARG}", exe.display())
}

/// Whether two commands start the same program the same way (Windows' paths ignore case).
#[cfg_attr(not(windows), allow(dead_code))]
fn same_command(a: &str, b: &str) -> bool {
    a.trim().to_lowercase() == b.trim().to_lowercase()
}

#[cfg(windows)]
#[allow(unsafe_code)]
mod system {
    use std::cell::{Cell, OnceCell};
    use std::ptr;
    use std::sync::mpsc;
    use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
    use std::time::Duration;

    use egui::{Context, ViewportId};
    use windows_sys::Win32::Foundation::{ERROR_FILE_NOT_FOUND, ERROR_SUCCESS, HINSTANCE, HWND, LPARAM, LRESULT, WIN32_ERROR, WPARAM};
    use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows_sys::Win32::System::Registry::{HKEY_CURRENT_USER, REG_SZ, RRF_RT_REG_BINARY, RRF_RT_REG_SZ, RegDeleteKeyValueW, RegGetValueW, RegSetKeyValueW};
    use windows_sys::Win32::UI::Shell::{
        NIF_ICON, NIF_MESSAGE, NIF_SHOWTIP, NIF_TIP, NIM_ADD, NIM_DELETE, NIM_MODIFY, NIM_SETVERSION, NIN_SELECT, NINF_KEY, NOTIFYICON_VERSION_4, NOTIFYICONDATAW,
        NOTIFYICONDATAW_0, Shell_NotifyIconW,
    };
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        AppendMenuW, CreatePopupMenu, CreateWindowExW, DefWindowProcW, DestroyIcon, DestroyMenu, DestroyWindow, DispatchMessageW, ENDSESSION_CLOSEAPP, GetMessageW, GetSystemMetrics, HICON, IDI_APPLICATION,
        IMAGE_ICON, KillTimer, LR_DEFAULTCOLOR, LoadIconW, LoadImageW, MF_SEPARATOR, MF_STRING, MSG, PostMessageW, PostQuitMessage, RegisterClassW, RegisterWindowMessageW, SM_CXSMICON,
        SM_CYSMICON, SetForegroundWindow, SetMenuDefaultItem, SetTimer, TPM_NONOTIFY, TPM_RETURNCMD, TPM_RIGHTBUTTON, TrackPopupMenu, TranslateMessage, WM_APP, WM_CLOSE,
        WM_CONTEXTMENU, WM_ENDSESSION, WM_NULL, WM_TIMER, WNDCLASSW, WS_EX_TOOLWINDOW, WS_OVERLAPPED,
    };

    use super::{Action, Startup};
    use crate::i18n::tr;

    /// The icon's own messages: what happens on it (`uCallbackMessage`).
    const WM_TRAY: u32 = WM_APP + 1;
    /// The tooltip asked changed (posted by the interface).
    const WM_TIP: u32 = WM_APP + 2;
    /// MailALM ends: the icon is taken out and the thread ends (posted by the interface). Not
    /// WM_CLOSE, which anything may send to a top-level window.
    const WM_END: u32 = WM_APP + 3;
    /// A keyboard selection of the icon (Enter, Space): `NIN_SELECT | NINF_KEY`, which
    /// windows-sys does not name.
    const NIN_KEYSELECT: u32 = NIN_SELECT | NINF_KEY;
    /// The one icon of the window.
    const ICON_ID: u32 = 1;
    /// The id of MailALM's icon among mailalm.exe's resources: winresource's `set_icon` gives it 1.
    const APP_ICON: usize = 1;
    /// Adding the icon is tried again while the shell refuses it (as the session opens, Explorer
    /// may not be ready yet): every 3 seconds, 20 times.
    const RETRY_TIMER: usize = 1;
    const RETRY_EVERY_MS: u32 = 3_000;
    const RETRIES: u32 = 20;
    /// The menu's items.
    const OPEN: usize = 1;
    const NEW_MAIL: usize = 2;
    const SYNC_ALL: usize = 3;
    const QUIT: usize = 4;

    /// The user's own Run key, its value for MailALM, and where Windows' startup apps say it is
    /// turned off.
    const RUN: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
    const APPROVED: &str = r"Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\Run";
    const VALUE: &str = "MailALM";

    /// What the interface and the icon's thread share.
    #[derive(Default)]
    struct Shared {
        /// Asked through the icon, not yet taken by the interface.
        actions: Mutex<Vec<Action>>,
        /// The tooltip asked last.
        tip: Mutex<String>,
    }

    /// A lock that a panic elsewhere does not make unusable (nothing here can be left half done).
    fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
        m.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The icon's thread's own state, for its window procedure. Read through a shared reference
    /// and cells only: the menu's modal loop calls the procedure again while it runs.
    struct Local {
        shared: Arc<Shared>,
        ctx: Context,
        /// The "TaskbarCreated" message (0 if Windows refused to register it).
        taskbar_created: u32,
        icon: HICON,
        /// The icon is the executable's own, to destroy; else a shared system icon.
        icon_owned: bool,
        /// The icon is in the notification area now.
        shown: Cell<bool>,
        /// The tries left to add it.
        retries: Cell<u32>,
        /// The right-click menu is open.
        menu_open: Cell<bool>,
        /// MailALM, or the session, ends: the icon is not added again.
        ended: Cell<bool>,
    }

    thread_local! {
        static LOCAL: OnceCell<Local> = const { OnceCell::new() };
    }

    /// Runs `f` on the thread's state, if it is set (never fails or panics: the window procedure
    /// must not unwind into Windows).
    fn with_local<R>(f: impl FnOnce(&Local) -> R) -> Option<R> {
        LOCAL.try_with(|l| l.get().map(f)).ok().flatten()
    }

    /// The interface's side: the icon's window, to post to.
    pub(super) struct Icon {
        window: HWND,
        shared: Arc<Shared>,
        /// The tooltip last given to the thread.
        tip: String,
        /// Says when the thread has taken the icon out and ended.
        done: mpsc::Receiver<()>,
    }

    impl Icon {
        pub(super) fn start(ctx: &Context) -> Option<Self> {
            let shared = Arc::new(Shared::default());
            "MailALM".clone_into(&mut *lock(&shared.tip));
            let (ready, made) = mpsc::channel::<isize>();
            let (finished, done) = mpsc::channel::<()>();
            let theirs = Arc::clone(&shared);
            let ctx = ctx.clone();
            let spawned = std::thread::Builder::new().name("mailalm-tray".to_owned()).spawn(move || run(theirs, ctx, ready, finished));
            if let Err(e) = spawned {
                log::warn!("the notification area's icon could not start: {e}");
                return None;
            }
            // The thread sends its window once made, or ends without one (its sender dropped).
            let window = made.recv().ok()? as HWND;
            Some(Self { window, shared, tip: "MailALM".to_owned(), done })
        }

        pub(super) fn actions(&self) -> Vec<Action> {
            std::mem::take(&mut *lock(&self.shared.actions))
        }

        pub(super) fn set_tip(&mut self, tip: &str) {
            if self.tip == tip {
                return;
            }
            tip.clone_into(&mut self.tip);
            tip.clone_into(&mut *lock(&self.shared.tip));
            // The shell is told by the icon's thread: a busy Explorer never holds the interface.
            // SAFETY: posting to a window handle is sound whatever the window's state (the call
            // fails if it is gone); the message carries no pointer.
            unsafe { PostMessageW(self.window, WM_TIP, 0, 0) };
        }
    }

    impl Drop for Icon {
        fn drop(&mut self) {
            // SAFETY: as in `set_tip`.
            unsafe { PostMessageW(self.window, WM_END, 0, 0) };
            // Waited for a moment, so that no icon is left behind once MailALM has ended.
            let _ = self.done.recv_timeout(Duration::from_secs(2));
        }
    }

    /// A NUL-terminated UTF-16 string.
    fn wide(text: &str) -> Vec<u16> {
        text.encode_utf16().chain(std::iter::once(0)).collect()
    }

    /// The icon's thread: its window, the icon added, then its message loop until MailALM ends.
    fn run(shared: Arc<Shared>, ctx: Context, ready: mpsc::Sender<isize>, finished: mpsc::Sender<()>) {
        // SAFETY: a null name asks for this program's own module, which is never freed.
        let instance = unsafe { GetModuleHandleW(ptr::null()) };
        let (icon, icon_owned) = load_icon(instance);
        let name = wide("TaskbarCreated");
        // SAFETY: `name` is NUL-terminated and lives through the call.
        let taskbar_created = unsafe { RegisterWindowMessageW(name.as_ptr()) };
        let local = Local {
            shared,
            ctx,
            taskbar_created,
            icon,
            icon_owned,
            shown: Cell::new(false),
            retries: Cell::new(RETRIES),
            menu_open: Cell::new(false),
            ended: Cell::new(false),
        };
        // A new thread: its cell is empty.
        if LOCAL.with(|l| l.set(local)).is_err() {
            return;
        }
        let class = wide("MailALM.NotificationArea");
        let wc = WNDCLASSW { lpfnWndProc: Some(window_proc), hInstance: instance, lpszClassName: class.as_ptr(), ..Default::default() };
        // SAFETY: `wc` names this module's window procedure and a class name that lives through
        // the call (and through CreateWindowExW below).
        if unsafe { RegisterClassW(&wc) } == 0 {
            log::warn!("the notification area's icon has no window class: {}", std::io::Error::last_os_error());
            destroy_icon();
            return;
        }
        let title = wide("MailALM");
        // A top-level window never shown (no WS_VISIBLE), a tool window so that nothing lists it.
        // SAFETY: the class registered above; strings that live through the call; no parent, no
        // menu, no creation data.
        let window = unsafe {
            CreateWindowExW(WS_EX_TOOLWINDOW, class.as_ptr(), title.as_ptr(), WS_OVERLAPPED, 0, 0, 0, 0, ptr::null_mut(), ptr::null_mut(), instance, ptr::null())
        };
        if window.is_null() {
            log::warn!("the notification area's icon has no window: {}", std::io::Error::last_os_error());
            destroy_icon();
            return;
        }
        add_or_retry(window);
        if ready.send(window as isize).is_ok() {
            let mut msg = MSG::default();
            // Until WM_QUIT (0), or an error (-1).
            // SAFETY: `msg` is a local the call fills.
            while unsafe { GetMessageW(&mut msg, ptr::null_mut(), 0, 0) } > 0 {
                // SAFETY: a message GetMessageW has just given, passed on to this thread's window.
                unsafe {
                    TranslateMessage(&msg);
                    DispatchMessageW(&msg);
                }
            }
        }
        end(window);
        // SAFETY: this thread's own window, destroyed once, by the thread that made it.
        unsafe { DestroyWindow(window) };
        destroy_icon();
        let _ = finished.send(());
    }

    /// MailALM's icon from mailalm.exe's resources (`build.rs`), at the size of the notification
    /// area's icons; Windows' generic program icon when the executable has none (a build without
    /// the resource compiler). The executable's own resource rather than the .ico bytes that
    /// `app_icon.rs` includes: Windows picks the picture drawn for that size and decodes it
    /// itself, and it is the icon Explorer shows for mailalm.exe.
    fn load_icon(instance: HINSTANCE) -> (HICON, bool) {
        // SAFETY: plain calls.
        let (width, height) = unsafe { (GetSystemMetrics(SM_CXSMICON), GetSystemMetrics(SM_CYSMICON)) };
        // An integer resource id, as MAKEINTRESOURCEW passes it.
        let id: *const u16 = ptr::without_provenance(APP_ICON);
        // SAFETY: `instance` is this program's module and an integer id is a valid resource name;
        // without LR_SHARED, the icon returned is this thread's to destroy (`destroy_icon`).
        let icon = unsafe { LoadImageW(instance, id, IMAGE_ICON, width, height, LR_DEFAULTCOLOR) };
        if !icon.is_null() {
            return (icon, true);
        }
        log::warn!("mailalm.exe has no icon of its own: the notification area shows Windows' generic one");
        // SAFETY: a system icon, shared: never destroyed.
        (unsafe { LoadIconW(ptr::null_mut(), IDI_APPLICATION) }, false)
    }

    /// Destroys the icon loaded, if it is this program's own.
    fn destroy_icon() {
        with_local(|l| {
            if l.icon_owned && !l.icon.is_null() {
                // SAFETY: the icon LoadImageW gave this thread, destroyed once (at its end).
                unsafe { DestroyIcon(l.icon) };
            }
        });
    }

    /// The icon's identity in the notification area, with the parts `flags` says are given.
    fn notify(window: HWND, flags: u32) -> NOTIFYICONDATAW {
        NOTIFYICONDATAW { cbSize: size_of::<NOTIFYICONDATAW>() as u32, hWnd: window, uID: ICON_ID, uFlags: flags, ..Default::default() }
    }

    /// A tooltip as `szTip` holds it: 127 UTF-16 units at most, then NUL.
    fn tip_units(text: &str) -> [u16; 128] {
        let mut units = [0u16; 128];
        for (slot, unit) in units.iter_mut().take(127).zip(text.encode_utf16()) {
            *slot = unit;
        }
        units
    }

    /// Puts the icon in the notification area, with the tooltip asked last; false when the shell
    /// refused (Explorer not started yet, or busy as the session opens).
    fn add(window: HWND) -> bool {
        with_local(|l| {
            if l.ended.get() {
                return false;
            }
            let tip = lock(&l.shared.tip).clone();
            // NIF_SHOWTIP: the standard tooltip, which NOTIFYICON_VERSION_4 hides otherwise.
            let data = NOTIFYICONDATAW { uCallbackMessage: WM_TRAY, hIcon: l.icon, szTip: tip_units(&tip), ..notify(window, NIF_MESSAGE | NIF_ICON | NIF_TIP | NIF_SHOWTIP) };
            // SAFETY: `data` is a whole NOTIFYICONDATAW (its size in cbSize) for this thread's
            // window, read during the call only.
            let mut added = unsafe { Shell_NotifyIconW(NIM_ADD, &data) } != 0;
            if !added {
                // Already there: "TaskbarCreated" also comes when the screen's scale changes,
                // the icons kept; or an add the busy shell timed out on but did. Brought up to
                // date instead.
                // SAFETY: as above.
                added = unsafe { Shell_NotifyIconW(NIM_MODIFY, &data) } != 0;
            }
            if added {
                // Version 4: a single click is NIN_SELECT, the right-click WM_CONTEXTMENU with
                // its position.
                let version = NOTIFYICONDATAW { Anonymous: NOTIFYICONDATAW_0 { uVersion: NOTIFYICON_VERSION_4 }, ..notify(window, 0) };
                // SAFETY: as above.
                unsafe { Shell_NotifyIconW(NIM_SETVERSION, &version) };
            }
            l.shown.set(added);
            added
        })
        .unwrap_or(false)
    }

    /// Adds the icon; while the shell refuses, tries again with a timer (`retry`).
    fn add_or_retry(window: HWND) {
        if !add(window) && with_local(|l| !l.ended.get()).unwrap_or(false) {
            with_local(|l| l.retries.set(RETRIES));
            // SAFETY: this thread's window; no timer procedure (WM_TIMER comes to the window).
            unsafe { SetTimer(window, RETRY_TIMER, RETRY_EVERY_MS, None) };
        }
    }

    /// The retry timer: one more try, until the icon is there or the tries are used up.
    fn retry(window: HWND) {
        let left = with_local(|l| {
            let left = l.retries.get().saturating_sub(1);
            l.retries.set(left);
            left
        })
        .unwrap_or(0);
        if add(window) || left == 0 {
            // SAFETY: this thread's window and its timer.
            unsafe { KillTimer(window, RETRY_TIMER) };
        }
    }

    /// The tooltip asked changed: given to the shell, if the icon is there (else it comes with
    /// the next add).
    fn update_tip(window: HWND) {
        with_local(|l| {
            if !l.shown.get() {
                return;
            }
            let tip = lock(&l.shared.tip).clone();
            let data = NOTIFYICONDATAW { szTip: tip_units(&tip), ..notify(window, NIF_TIP | NIF_SHOWTIP) };
            // SAFETY: as in `add`.
            unsafe { Shell_NotifyIconW(NIM_MODIFY, &data) };
        });
    }

    /// MailALM, or the session, ends: the icon is taken out of the notification area, for good.
    fn end(window: HWND) {
        with_local(|l| {
            l.ended.set(true);
            // SAFETY: this thread's window and its timer (killing a timer not set only fails).
            unsafe { KillTimer(window, RETRY_TIMER) };
            if l.shown.replace(false) {
                let data = notify(window, 0);
                // SAFETY: as in `add`.
                unsafe { Shell_NotifyIconW(NIM_DELETE, &data) };
            }
        });
    }

    /// The window's procedure. It never panics (a panic cannot unwind through Windows): no
    /// unwrap, no index, the state read through `with_local`.
    extern "system" fn window_proc(window: HWND, message: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
        match message {
            WM_TRAY => {
                clicked(window, wparam, lparam);
                0
            }
            WM_TIP => {
                update_tip(window);
                0
            }
            WM_TIMER if wparam == RETRY_TIMER => {
                retry(window);
                0
            }
            // The session ends (wparam true). Nothing holds it: winit does not answer
            // WM_QUERYENDSESSION and neither does this window, so Windows' default (yes) stands,
            // and the close dialog (`ui/quit.rs`) is never asked.
            WM_ENDSESSION => {
                if wparam != 0 {
                    if (lparam as u32) & ENDSESSION_CLOSEAPP != 0 {
                        // An installer or Windows Update asks MailALM to close (Restart Manager),
                        // and Windows does not end it: MailALM quits as Quit MailALM does (asking
                        // first while mail has not left), its icon taken out at its end.
                        queue(Action::Quit);
                    } else {
                        // Signing out or shutting down: Windows ends MailALM right after this,
                        // without WM_CLOSE or anything run at exit; the icon is taken out now.
                        end(window);
                    }
                }
                0
            }
            WM_END => {
                end(window);
                // Ends this thread's loop, and a menu's modal loop first if one is open.
                // SAFETY: plain call.
                unsafe { PostQuitMessage(0) };
                0
            }
            // This window is not closed by others: it ends with MailALM (WM_END).
            WM_CLOSE => 0,
            _ if message != 0 && with_local(|l| l.taskbar_created == message).unwrap_or(false) => {
                // Explorer started again: the notification area is new and empty.
                with_local(|l| l.shown.set(false));
                add_or_retry(window);
                0
            }
            // SAFETY: the arguments Windows gave this procedure, passed on as they came.
            _ => unsafe { DefWindowProcW(window, message, wparam, lparam) },
        }
    }

    /// Something happened on the icon (NOTIFYICON_VERSION_4): the event in the low word of
    /// `lparam`; for the menu, its position in screen pixels in the two words of `wparam`.
    fn clicked(window: HWND, wparam: WPARAM, lparam: LPARAM) {
        let event = (lparam & 0xffff) as u32;
        let action = match event {
            NIN_SELECT | NIN_KEYSELECT => Some(Action::Show),
            WM_CONTEXTMENU => {
                let x = i32::from((wparam & 0xffff) as u16 as i16);
                let y = i32::from(((wparam >> 16) & 0xffff) as u16 as i16);
                menu(window, x, y)
            }
            _ => None,
        };
        if let Some(action) = action {
            queue(action);
        }
    }

    /// Hands `action` to the interface, and wakes it (`logic` takes it, even while the window is
    /// hidden or minimized).
    fn queue(action: Action) {
        with_local(|l| {
            lock(&l.shared.actions).push(action);
            l.ctx.request_repaint_of(ViewportId::ROOT);
        });
    }

    /// The right-click menu, at `x`, `y`; what was chosen in it.
    fn menu(window: HWND, x: i32, y: i32) -> Option<Action> {
        // Its loop dispatches this window's messages: a second right-click meanwhile is ignored.
        if with_local(|l| l.menu_open.replace(true)).unwrap_or(true) {
            return None;
        }
        let chosen = track_menu(window, x, y);
        with_local(|l| l.menu_open.set(false));
        match usize::try_from(chosen).unwrap_or(0) {
            OPEN => Some(Action::Show),
            NEW_MAIL => Some(Action::NewMail),
            SYNC_ALL => Some(Action::SyncAll),
            QUIT => Some(Action::Quit),
            _ => None,
        }
    }

    /// Shows the menu until the user chooses or leaves it: the item chosen, else 0.
    fn track_menu(window: HWND, x: i32, y: i32) -> i32 {
        // SAFETY: plain call; the menu is destroyed below.
        let menu = unsafe { CreatePopupMenu() };
        if menu.is_null() {
            return 0;
        }
        // The shortcut after a tab, as Windows' menus show it.
        let sync = format!("{}\tF9", tr("Send and receive all"));
        let items = [(OPEN, tr("Open MailALM")), (NEW_MAIL, tr("New mail")), (SYNC_ALL, sync.as_str()), (0, ""), (QUIT, tr("Quit MailALM"))];
        for (id, label) in items {
            let text = wide(label);
            // SAFETY: `menu` is the menu made above; `text` is NUL-terminated and lives through
            // the call (the menu keeps its own copy).
            unsafe {
                if id == 0 {
                    AppendMenuW(menu, MF_SEPARATOR, 0, ptr::null());
                } else {
                    AppendMenuW(menu, MF_STRING, id, text.as_ptr());
                }
            }
        }
        // SAFETY: the menu above and this thread's window. The usual dance for a notification
        // area's menu: the window brought to the front first, else the menu does not close when
        // the user clicks elsewhere; a message posted after, so that a second right-click opens
        // it again at once.
        unsafe {
            SetMenuDefaultItem(menu, OPEN as u32, 0);
            SetForegroundWindow(window);
            let chosen = TrackPopupMenu(menu, TPM_RETURNCMD | TPM_NONOTIFY | TPM_RIGHTBUTTON, x, y, 0, window, ptr::null());
            PostMessageW(window, WM_NULL, 0, 0);
            DestroyMenu(menu);
            chosen
        }
    }

    // ---- started with Windows ----

    /// A Windows error code as a sentence.
    fn check(code: WIN32_ERROR) -> Result<(), String> {
        if code == ERROR_SUCCESS { Ok(()) } else { Err(std::io::Error::from_raw_os_error(code as i32).to_string()) }
    }

    pub(super) fn startup() -> Startup {
        let Some(command) = read_text(RUN, VALUE) else { return Startup::Off };
        let ours = std::env::current_exe().ok().map(|exe| super::startup_command(&exe));
        if !ours.as_deref().is_some_and(|ours| super::same_command(&command, ours)) {
            Startup::Elsewhere(command)
        } else if turned_off() {
            Startup::TurnedOff
        } else {
            Startup::On
        }
    }

    pub(super) fn set_startup(on: bool) -> Result<(), String> {
        if on {
            let exe = std::env::current_exe().map_err(|e| e.to_string())?;
            let command = wide(&super::startup_command(&exe));
            let bytes = u32::try_from(command.len() * 2).map_err(|_| "The path of MailALM is too long.".to_owned())?;
            let (key, value) = (wide(RUN), wide(VALUE));
            // SAFETY: NUL-terminated strings that live through the call; `command` is `bytes`
            // long, its NUL included, as REG_SZ wants. The key is made if it is missing.
            check(unsafe { RegSetKeyValueW(HKEY_CURRENT_USER, key.as_ptr(), value.as_ptr(), REG_SZ, command.as_ptr().cast(), bytes) })?;
        } else {
            delete(RUN, VALUE)?;
        }
        // Turned off in Windows' startup apps: turned on again with the switch (the entry that
        // says so removed), and nothing left behind once off.
        delete(APPROVED, VALUE)
    }

    /// Deletes a value of the user's registry; one already missing is fine.
    fn delete(key: &str, value: &str) -> Result<(), String> {
        let (key, value) = (wide(key), wide(value));
        // SAFETY: NUL-terminated strings that live through the call.
        let code = unsafe { RegDeleteKeyValueW(HKEY_CURRENT_USER, key.as_ptr(), value.as_ptr()) };
        if code == ERROR_FILE_NOT_FOUND { Ok(()) } else { check(code) }
    }

    /// A text value of the user's registry; `None` when missing or unreadable.
    fn read_text(key: &str, value: &str) -> Option<String> {
        let (key, value) = (wide(key), wide(value));
        let mut size = 0u32;
        // SAFETY: NUL-terminated strings that live through the call; no buffer: the size alone
        // is asked, in bytes.
        let code = unsafe { RegGetValueW(HKEY_CURRENT_USER, key.as_ptr(), value.as_ptr(), RRF_RT_REG_SZ, ptr::null_mut(), ptr::null_mut(), &mut size) };
        if code != ERROR_SUCCESS {
            return None;
        }
        let mut text = vec![0u16; (size as usize).div_ceil(2)];
        let mut size = u32::try_from(text.len() * 2).ok()?;
        // SAFETY: `text` holds `size` bytes, and the call writes no more than `size` says.
        let code = unsafe { RegGetValueW(HKEY_CURRENT_USER, key.as_ptr(), value.as_ptr(), RRF_RT_REG_SZ, ptr::null_mut(), text.as_mut_ptr().cast(), &mut size) };
        if code != ERROR_SUCCESS {
            return None;
        }
        let end = text.iter().position(|&u| u == 0).unwrap_or(text.len());
        Some(String::from_utf16_lossy(&text[..end]))
    }

    /// Whether Windows' startup apps (Task Manager, Settings) say MailALM is turned off. Not
    /// documented: Windows keeps 12 bytes there, the first one 2 (or 6) when on and 3 (or 7) when
    /// off; an odd first byte is taken as off.
    fn turned_off() -> bool {
        let (key, value) = (wide(APPROVED), wide(VALUE));
        let mut data = [0u8; 64];
        let mut size = data.len() as u32;
        // SAFETY: NUL-terminated strings that live through the call; `data` holds `size` bytes.
        let code = unsafe { RegGetValueW(HKEY_CURRENT_USER, key.as_ptr(), value.as_ptr(), RRF_RT_REG_BINARY, ptr::null_mut(), data.as_mut_ptr().cast(), &mut size) };
        code == ERROR_SUCCESS && size > 0 && (data[0] & 1) == 1
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn a_tooltip_is_cut_to_what_the_shell_holds() {
            let short = tip_units("MailALM · 3 unread");
            assert_eq!(String::from_utf16_lossy(&short[..18]), "MailALM · 3 unread");
            assert_eq!(short[18], 0);
            let long = tip_units(&"x".repeat(300));
            assert_eq!(long.iter().filter(|&&u| u == u16::from(b'x')).count(), 127);
            assert_eq!(long[127], 0, "always NUL-terminated");
        }
    }
}

#[cfg(not(windows))]
mod system {
    use egui::Context;

    use super::{Action, Startup};

    /// No notification area here: MailALM closes with its window.
    pub(super) struct Icon;

    impl Icon {
        pub(super) fn start(_ctx: &Context) -> Option<Self> {
            None
        }

        pub(super) fn actions(&self) -> Vec<Action> {
            Vec::new()
        }

        pub(super) fn set_tip(&mut self, _tip: &str) {}
    }

    pub(super) fn startup() -> Startup {
        Startup::Off
    }

    pub(super) fn set_startup(_on: bool) -> Result<(), String> {
        Err("Starting with the system is done on Windows only.".to_owned())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn windows_starts_this_program_quoted_in_the_notification_area() {
        let command = startup_command(Path::new(r"C:\Program Files\MailALM\mailalm.exe"));
        assert_eq!(command, r#""C:\Program Files\MailALM\mailalm.exe" --tray"#);
        assert!(same_command(&command, r#""c:\program files\mailalm\MAILALM.EXE" --tray "#));
        assert!(!same_command(&command, r#""D:\MailALM\mailalm.exe" --tray"#));
    }
}
