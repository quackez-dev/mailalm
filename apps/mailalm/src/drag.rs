//! Attachments dragged out of MailALM to a folder of Explorer (or to any program that takes
//! files).
//!
//! The files are written first, with the Mark-of-the-Web, in a folder of MailALM's own (`TempFolder`,
//! emptied at start and at exit); then the shell's own data object for those files
//! (`CIDLData_CreateFromIDArray`) is handed to the shell's drag loop (`SHDoDragDrop`, with its own
//! drop source and its own picture). The drop copies the files: Explorer keeps their mark. Only
//! copying is offered, never moving or linking.
//!
//! This is one of the app's two modules with `unsafe` code (Windows only; the other is `tray.rs`).
//! It owns what it creates: each item id list is freed once, the data object is released once, OLE
//! is left as many times as it was entered. Nothing it reads comes from a message: the paths are
//! MailALM's own.

use std::path::{Path, PathBuf};

/// How the drag ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Dragged {
    /// Dropped somewhere that took the files.
    Dropped,
    /// Let go where nothing takes files, or cancelled with Esc.
    Cancelled,
}

/// Drags `files`, all in `folder`, until the user lets go. Blocks meanwhile: the shell runs its
/// own loop (the windows keep being drawn by Windows, not by MailALM).
pub fn drag_files(folder: &Path, files: &[PathBuf]) -> Result<Dragged, String> {
    if files.is_empty() {
        return Ok(Dragged::Cancelled);
    }
    if files.iter().any(|f| f.parent() != Some(folder)) {
        return Err("The files to drag are not in one folder.".to_owned());
    }
    system::drag(folder, files)
}

#[cfg(windows)]
#[allow(unsafe_code)]
mod system {
    use std::ffi::c_void;
    use std::os::windows::ffi::OsStrExt;
    use std::path::{Path, PathBuf};
    use std::ptr;

    use windows_sys::Win32::Foundation::{DRAGDROP_S_DROP, HWND, LPARAM, POINT};
    use windows_sys::Win32::Graphics::Gdi::ScreenToClient;
    use windows_sys::Win32::System::Ole::{DROPEFFECT_COPY, OleInitialize, OleUninitialize};
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::GetActiveWindow;
    use windows_sys::Win32::UI::Shell::Common::ITEMIDLIST;
    use windows_sys::Win32::UI::Shell::{CIDLData_CreateFromIDArray, ILCreateFromPathW, ILFindLastID, ILFree, SHDoDragDrop};
    use windows_sys::Win32::UI::WindowsAndMessaging::{GetCursorPos, PostMessageW, WM_LBUTTONUP};

    use super::Dragged;

    /// An item id list the shell made for a path: freed when dropped.
    struct Pidl(*mut ITEMIDLIST);

    impl Drop for Pidl {
        fn drop(&mut self) {
            // SAFETY: the pointer came from ILCreateFromPathW, is not null, and is freed only here.
            unsafe { ILFree(self.0) }
        }
    }

    /// The shell's item id list for a path that exists.
    fn pidl(path: &Path) -> Result<Pidl, String> {
        let wide: Vec<u16> = path.as_os_str().encode_wide().chain(std::iter::once(0)).collect();
        // SAFETY: `wide` is a NUL-terminated UTF-16 string that lives through the call.
        let p = unsafe { ILCreateFromPathW(wide.as_ptr()) };
        if p.is_null() { Err(format!("Windows does not find {}.", path.display())) } else { Ok(Pidl(p)) }
    }

    /// The start of a COM interface's table: IUnknown's three entries.
    #[repr(C)]
    struct UnknownTable {
        _query_interface: usize,
        _add_ref: usize,
        release: unsafe extern "system" fn(*mut c_void) -> u32,
    }

    /// Releases a COM object once, through its IUnknown table.
    ///
    /// # Safety
    /// `object` is a live COM interface pointer that the caller owns one reference to.
    unsafe fn release(object: *mut c_void) {
        // SAFETY: a COM interface pointer points to a pointer to its table, which starts with
        // IUnknown's QueryInterface, AddRef and Release.
        unsafe {
            let table = *object.cast::<*const UnknownTable>();
            ((*table).release)(object);
        }
    }

    /// The shell's loop took the mouse's release: it is sent again to the window, so that egui
    /// does not take the button as still held.
    fn release_button(window: HWND) {
        if window.is_null() {
            return;
        }
        let mut p = POINT { x: 0, y: 0 };
        // SAFETY: plain calls on a window of this thread and a local POINT.
        unsafe {
            if GetCursorPos(&mut p) == 0 || ScreenToClient(window, &mut p) == 0 {
                return;
            }
            // The client position packed as WM_LBUTTONUP wants it: x in the low word, y in the
            // high word, each a 16-bit signed value.
            let packed = (u32::from(p.y as u16) << 16) | u32::from(p.x as u16);
            PostMessageW(window, WM_LBUTTONUP, 0, packed as LPARAM);
        }
    }

    pub(super) fn drag(folder: &Path, files: &[PathBuf]) -> Result<Dragged, String> {
        let parent = pidl(folder)?;
        let lists = files.iter().map(|f| pidl(f)).collect::<Result<Vec<Pidl>, String>>()?;
        // Each file's own id, relative to the folder it is in (the last one of its list): it
        // points into its list, which lives until the end.
        // SAFETY: each list is a valid one the shell made.
        let children: Vec<*const ITEMIDLIST> = lists.iter().map(|l| unsafe { ILFindLastID(l.0) }.cast_const()).collect();
        if children.iter().any(|c| c.is_null()) {
            return Err("Windows does not find the files to drag.".to_owned());
        }
        let count = u32::try_from(children.len()).map_err(|_| "Too many files to drag.".to_owned())?;

        // OLE on this thread. The window library set it up already for its own drops: then this
        // only counts one more use, given back below.
        // SAFETY: the reserved argument is null, as required.
        let ole = unsafe { OleInitialize(ptr::null()) };
        if ole < 0 {
            return Err(format!("Windows refused the drag (OLE: {ole:#x})."));
        }
        let mut data: *mut c_void = ptr::null_mut();
        // SAFETY: `parent` and every child are valid lists, `count` is the number of children,
        // and `data` receives an IDataObject this function owns.
        let made = unsafe { CIDLData_CreateFromIDArray(parent.0, count, children.as_ptr(), &mut data) };
        let result = if made < 0 || data.is_null() {
            Err(format!("Windows refused the drag (data object: {made:#x})."))
        } else {
            // SAFETY: plain call; the window is this thread's active one (where the drag began).
            let window = unsafe { GetActiveWindow() };
            let mut effect = 0u32;
            // SAFETY: `data` is the live data object above; a null drop source asks the shell for
            // its own; `effect` is a local.
            let done = unsafe { SHDoDragDrop(window, data, ptr::null_mut(), DROPEFFECT_COPY, &mut effect) };
            // SAFETY: the one reference CIDLData_CreateFromIDArray gave, released once.
            unsafe { release(data) };
            release_button(window);
            if done < 0 {
                Err(format!("The drag did not work (Windows: {done:#x})."))
            } else if done == DRAGDROP_S_DROP {
                Ok(Dragged::Dropped)
            } else {
                Ok(Dragged::Cancelled)
            }
        };
        // SAFETY: matches the OleInitialize that succeeded above.
        unsafe { OleUninitialize() };
        result
    }
}

#[cfg(not(windows))]
mod system {
    use std::path::{Path, PathBuf};

    use super::Dragged;

    pub(super) fn drag(_folder: &Path, _files: &[PathBuf]) -> Result<Dragged, String> {
        Err("Dragging files out is done on Windows only.".to_owned())
    }
}
