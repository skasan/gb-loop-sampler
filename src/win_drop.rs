//! Drag & drop of files onto the plugin window (Windows).
//!
//! Why this module exists: the editor polls egui's `raw.dropped_files`,
//! but in this plugin's windowing stack that field is never populated.
//! baseview (the window layer under nih_plug_egui) does register an OLE
//! `IDropTarget` on the plugin window and produces drag events, but the
//! egui-baseview translation layer ignores those events entirely and
//! never answers `AcceptDrop`, so the OS reports DROPEFFECT_NONE for the
//! whole drag and no drop is ever delivered to egui.
//!
//! The fix is kept inside this crate: we register our own `IDropTarget`
//! on the same window (revoking baseview's never-accepting one first).
//! Dropped paths and the hover state are published through
//! [`WinDropState`], which the editor polls every frame. On non-Windows
//! platforms everything here is a no-op and the editor falls back to
//! egui's own drop reporting.
//!
//! The COM objects below are implemented directly against the stable
//! Windows COM ABI (the same vtable layout every `IDropTarget`
//! implementation uses); only the FFI declarations come from
//! `windows-sys`.

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

/// Shared state between the OLE drop target (called on the editor
/// window's thread) and the editor's draw code (same thread in practice,
/// but all fields are synchronized anyway).
pub struct WinDropState {
    /// Paths delivered by completed drops, drained by the editor.
    queue: Mutex<Vec<PathBuf>>,
    /// True while a file drag hovers over the window.
    hover: AtomicBool,
    /// Paths of the files currently being dragged over the window
    /// (used for the drop hint text).
    hover_files: Mutex<Vec<PathBuf>>,
    /// Windows registration bookkeeping (HWND and our target object,
    /// stored as integers so the state stays `Send`/`Sync`).
    #[cfg(target_os = "windows")]
    reg: Mutex<RegState>,
}

#[cfg(target_os = "windows")]
#[derive(Default)]
struct RegState {
    hwnd: isize,
    target: usize,
    attempts: u32,
}

impl WinDropState {
    pub fn new() -> Arc<Self> {
        Arc::new(Self {
            queue: Mutex::new(Vec::new()),
            hover: AtomicBool::new(false),
            hover_files: Mutex::new(Vec::new()),
            #[cfg(target_os = "windows")]
            reg: Mutex::new(RegState::default()),
        })
    }

    /// Drain the paths from completed drops.
    pub fn take_dropped(&self) -> Vec<PathBuf> {
        let mut q = self.queue.lock().unwrap_or_else(|e| e.into_inner());
        std::mem::take(&mut *q)
    }

    /// True while files are being dragged over the window.
    pub fn is_hovering(&self) -> bool {
        self.hover.load(Ordering::Relaxed)
    }

    /// File names of the currently hovered files (for the hint text).
    pub fn hover_file_names(&self) -> Vec<String> {
        self.hover_files
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .iter()
            .map(|p| {
                p.file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_else(|| p.to_string_lossy().into_owned())
            })
            .collect()
    }

    fn set_hover(&self, files: Vec<PathBuf>) {
        *self.hover_files.lock().unwrap_or_else(|e| e.into_inner()) = files;
        self.hover.store(true, Ordering::Relaxed);
    }

    fn clear_hover(&self) {
        self.hover_files
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clear();
        self.hover.store(false, Ordering::Relaxed);
    }

    fn push_dropped(&self, files: Vec<PathBuf>) {
        self.queue
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .extend(files);
    }
}

/// Make sure our drop target is registered on the editor window.
/// Called from the editor's draw function; on Windows the draw calls
/// happen on the thread that owns the window, which is the thread OLE
/// requires registration to happen on. No-op elsewhere.
#[cfg(not(target_os = "windows"))]
pub fn ensure_registered(_state: &Arc<WinDropState>) {}

// ---------------------------------------------------------------------------
// Windows implementation
// ---------------------------------------------------------------------------

#[cfg(target_os = "windows")]
pub fn ensure_registered(state: &Arc<WinDropState>) {
    use windows_sys::Win32::Foundation::HWND;
    use windows_sys::Win32::System::Ole::{RegisterDragDrop, RevokeDragDrop};
    use windows_sys::Win32::UI::WindowsAndMessaging::IsWindow;

    // Fast path: already registered on a window that still exists.
    {
        let mut reg = state.reg.lock().unwrap_or_else(|e| e.into_inner());
        if reg.hwnd != 0 && unsafe { IsWindow(reg.hwnd as HWND) } != 0 {
            return;
        }
        // Throttle window hunting to about every 30 calls while
        // unregistered, so a failed hunt does not run every frame.
        reg.attempts = reg.attempts.wrapping_add(1);
        if reg.hwnd == 0 && reg.target == 0 && reg.attempts % 30 != 1 {
            return;
        }
    }

    // If bookkeeping for a previous window remains, that window is gone
    // (checked above), and with it OLE's registration. Release our
    // ownership reference on the old target object.
    let stale_target = {
        let mut reg = state.reg.lock().unwrap_or_else(|e| e.into_inner());
        let t = reg.target;
        reg.target = 0;
        reg.hwnd = 0;
        t
    };
    if stale_target != 0 {
        unsafe {
            let target = stale_target as *mut DropTarget;
            ((*(*target).vtbl).release)(target);
        }
    }

    let Some(hwnd) = find_editor_window() else {
        return;
    };
    unsafe {
        // Replace baseview's drop target (which never accepts drops)
        // with ours. If registration fails, drops simply stay broken
        // exactly as before; nothing else is affected.
        let _ = RevokeDragDrop(hwnd);
        let target = Box::into_raw(Box::new(DropTarget::new(state.clone())));
        let hr = RegisterDragDrop(hwnd, target as *mut std::ffi::c_void);
        if hr < 0 {
            drop(Box::from_raw(target));
            return;
        }
        let mut reg = state.reg.lock().unwrap_or_else(|e| e.into_inner());
        reg.hwnd = hwnd as isize;
        reg.target = target as usize;
    }
}

/// Find this editor instance's baseview window: a child window of this
/// process whose class name starts with `Baseview-` (baseview appends a
/// random GUID) and which is owned by the calling thread. The editor's
/// draw calls run on the thread that created the window, so matching the
/// current thread identifies the right window for this instance.
#[cfg(target_os = "windows")]
fn find_editor_window() -> Option<windows_sys::Win32::Foundation::HWND> {
    use windows_sys::Win32::Foundation::{HWND, LPARAM};
    use windows_sys::Win32::System::Threading::{GetCurrentProcessId, GetCurrentThreadId};
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        EnumChildWindows, EnumWindows, GetClassNameW, GetWindowThreadProcessId,
    };

    struct Hunt {
        pid: u32,
        tid: u32,
        found: HWND,
    }

    unsafe extern "system" fn enum_child(hwnd: HWND, lparam: LPARAM) -> i32 {
        let hunt = &mut *(lparam as *mut Hunt);
        if unsafe { GetWindowThreadProcessId(hwnd, std::ptr::null_mut()) } == hunt.tid {
            let mut buf = [0u16; 64];
            let n = unsafe { GetClassNameW(hwnd, buf.as_mut_ptr(), buf.len() as i32) };
            if n > 0 {
                let name = String::from_utf16_lossy(&buf[..n as usize]);
                if name.starts_with("Baseview-") {
                    hunt.found = hwnd;
                    return 0; // stop enumerating
                }
            }
        }
        1 // continue
    }

    unsafe extern "system" fn enum_top(hwnd: HWND, lparam: LPARAM) -> i32 {
        let hunt = &mut *(lparam as *mut Hunt);
        let mut pid = 0u32;
        unsafe { GetWindowThreadProcessId(hwnd, &mut pid) };
        if pid == hunt.pid {
            unsafe { EnumChildWindows(hwnd, Some(enum_child), lparam) };
            if !hunt.found.is_null() {
                return 0; // stop enumerating
            }
        }
        1 // continue
    }

    let mut hunt = Hunt {
        pid: unsafe { GetCurrentProcessId() },
        tid: unsafe { GetCurrentThreadId() },
        found: std::ptr::null_mut(),
    };
    unsafe {
        EnumWindows(Some(enum_top), &mut hunt as *mut Hunt as LPARAM);
    }
    if hunt.found.is_null() {
        None
    } else {
        Some(hunt.found)
    }
}

// ---------------------------------------------------------------------------
// The IDropTarget COM object (stable COM ABI, defined locally)
// ---------------------------------------------------------------------------

#[cfg(target_os = "windows")]
mod imp {
    use super::WinDropState;
    use std::ffi::c_void;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicU32, Ordering};
    use std::sync::Arc;
    use windows_sys::core::{GUID, HRESULT};
    use windows_sys::Win32::Foundation::POINTL;
    use windows_sys::Win32::System::Com::FORMATETC;
    use windows_sys::Win32::System::Ole::{ReleaseStgMedium, CF_HDROP, DROPEFFECT_COPY, DROPEFFECT_NONE};
    use windows_sys::Win32::System::Com::STGMEDIUM;
    use windows_sys::Win32::UI::Shell::DragQueryFileW;

    const S_OK: HRESULT = 0;
    const E_NOINTERFACE: HRESULT = 0x8000_4002u32 as i32;
    const E_POINTER: HRESULT = 0x8000_4003u32 as i32;

    // {00000000-0000-0000-C000-000000000046}
    const IID_IUNKNOWN: GUID = GUID {
        data1: 0x0000_0000,
        data2: 0,
        data3: 0,
        data4: [0xC0, 0, 0, 0, 0, 0, 0, 0x46],
    };
    // {00000122-0000-0000-C000-000000000046}
    const IID_IDROP_TARGET: GUID = GUID {
        data1: 0x0000_0122,
        data2: 0,
        data3: 0,
        data4: [0xC0, 0, 0, 0, 0, 0, 0, 0x46],
    };

    fn guid_eq(a: &GUID, b: &GUID) -> bool {
        a.data1 == b.data1 && a.data2 == b.data2 && a.data3 == b.data3 && a.data4 == b.data4
    }

    #[repr(C)]
    pub struct DropTarget {
        pub vtbl: *const DropTargetVtbl,
        refcount: AtomicU32,
        state: Arc<WinDropState>,
    }

    // The vtable is immutable and static, the refcount is atomic, and the
    // shared state synchronizes itself, so the object can safely be
    // called from OLE on the window thread while the editor reads the
    // published state.
    unsafe impl Send for DropTarget {}
    unsafe impl Sync for DropTarget {}

    #[repr(C)]
    pub struct DropTargetVtbl {
        pub query_interface:
            unsafe extern "system" fn(*mut DropTarget, *const GUID, *mut *mut c_void) -> HRESULT,
        pub add_ref: unsafe extern "system" fn(*mut DropTarget) -> u32,
        pub release: unsafe extern "system" fn(*mut DropTarget) -> u32,
        pub drag_enter:
            unsafe extern "system" fn(*mut DropTarget, *mut c_void, u32, POINTL, *mut u32) -> HRESULT,
        pub drag_over:
            unsafe extern "system" fn(*mut DropTarget, u32, POINTL, *mut u32) -> HRESULT,
        pub drag_leave: unsafe extern "system" fn(*mut DropTarget) -> HRESULT,
        pub drop:
            unsafe extern "system" fn(*mut DropTarget, *mut c_void, u32, POINTL, *mut u32) -> HRESULT,
    }

    static VTBL: DropTargetVtbl = DropTargetVtbl {
        query_interface: dt_query_interface,
        add_ref: dt_add_ref,
        release: dt_release,
        drag_enter: dt_drag_enter,
        drag_over: dt_drag_over,
        drag_leave: dt_drag_leave,
        drop: dt_drop,
    };

    impl DropTarget {
        pub fn new(state: Arc<WinDropState>) -> Self {
            Self {
                vtbl: &VTBL,
                refcount: AtomicU32::new(1),
                state,
            }
        }
    }

    unsafe extern "system" fn dt_query_interface(
        this: *mut DropTarget,
        riid: *const GUID,
        ppv: *mut *mut c_void,
    ) -> HRESULT {
        if ppv.is_null() {
            return E_POINTER;
        }
        unsafe {
            *ppv = std::ptr::null_mut();
            if !riid.is_null()
                && (guid_eq(&*riid, &IID_IUNKNOWN) || guid_eq(&*riid, &IID_IDROP_TARGET))
            {
                ((*(*this).vtbl).add_ref)(this);
                *ppv = this as *mut c_void;
                return S_OK;
            }
        }
        E_NOINTERFACE
    }

    unsafe extern "system" fn dt_add_ref(this: *mut DropTarget) -> u32 {
        unsafe { (*this).refcount.fetch_add(1, Ordering::SeqCst) + 1 }
    }

    unsafe extern "system" fn dt_release(this: *mut DropTarget) -> u32 {
        let prev = unsafe { (*this).refcount.fetch_sub(1, Ordering::SeqCst) };
        if prev == 1 {
            unsafe { drop(Box::from_raw(this)) };
            0
        } else {
            prev - 1
        }
    }

    /// The first fields of IDataObject's vtable (stable COM ABI). Only
    /// the slots this module calls are typed; the rest are opaque.
    #[repr(C)]
    struct IDataObjectVtbl {
        _query_interface: *const c_void,
        _add_ref: *const c_void,
        _release: *const c_void,
        get_data:
            unsafe extern "system" fn(*mut c_void, *const FORMATETC, *mut STGMEDIUM) -> HRESULT,
        _get_data_here: *const c_void,
        query_get_data: unsafe extern "system" fn(*mut c_void, *const FORMATETC) -> HRESULT,
        _get_canonical_format_etc: *const c_void,
        _set_data: *const c_void,
        _enum_format_etc: *const c_void,
        _d_advise: *const c_void,
        _d_unadvise: *const c_void,
        _enum_d_advise: *const c_void,
    }

    fn hdrop_format() -> FORMATETC {
        FORMATETC {
            cfFormat: CF_HDROP,
            ptd: std::ptr::null_mut(),
            dwAspect: 1, // DVASPECT_CONTENT
            lindex: -1,
            tymed: 1, // TYMED_HGLOBAL
        }
    }

    /// Extract the file paths from a drag data object, or return an
    /// empty vec when it does not carry files (CF_HDROP).
    fn extract_paths(data_obj: *mut c_void) -> Vec<PathBuf> {
        if data_obj.is_null() {
            return Vec::new();
        }
        unsafe {
            let vtbl = *(data_obj as *const *const IDataObjectVtbl);
            let format = hdrop_format();
            if ((*vtbl).query_get_data)(data_obj, &format) != S_OK {
                return Vec::new();
            }
            let mut medium: STGMEDIUM = std::mem::zeroed();
            if ((*vtbl).get_data)(data_obj, &format, &mut medium) != S_OK {
                return Vec::new();
            }
            let mut paths = Vec::new();
            if medium.tymed == 1 {
                // TYMED_HGLOBAL
                let hdrop = medium.u.hGlobal;
                let count = DragQueryFileW(hdrop, 0xFFFF_FFFF, std::ptr::null_mut(), 0);
                for i in 0..count {
                    let len = DragQueryFileW(hdrop, i, std::ptr::null_mut(), 0);
                    if len == 0 {
                        continue;
                    }
                    let mut buf = vec![0u16; len as usize + 1];
                    let written =
                        DragQueryFileW(hdrop, i, buf.as_mut_ptr(), buf.len() as u32);
                    if written > 0 {
                        use std::os::windows::ffi::OsStringExt;
                        let s = std::ffi::OsString::from_wide(&buf[..written as usize]);
                        paths.push(PathBuf::from(s));
                    }
                }
            }
            ReleaseStgMedium(&mut medium);
            paths
        }
    }

    fn set_effect(effect: *mut u32, allowed_and_wanted: bool) {
        if !effect.is_null() {
            unsafe {
                let allowed = *effect;
                *effect = if allowed_and_wanted && (allowed & DROPEFFECT_COPY) != 0 {
                    DROPEFFECT_COPY
                } else {
                    DROPEFFECT_NONE
                };
            }
        }
    }

    unsafe extern "system" fn dt_drag_enter(
        this: *mut DropTarget,
        data_obj: *mut c_void,
        _key_state: u32,
        _pt: POINTL,
        effect: *mut u32,
    ) -> HRESULT {
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let state = unsafe { (*this).state.clone() };
            let paths = extract_paths(data_obj);
            let has_files = !paths.is_empty();
            if has_files {
                state.set_hover(paths);
            }
            set_effect(effect, has_files);
        }));
        if result.is_err() {
            set_effect(effect, false);
        }
        S_OK
    }

    unsafe extern "system" fn dt_drag_over(
        this: *mut DropTarget,
        _key_state: u32,
        _pt: POINTL,
        effect: *mut u32,
    ) -> HRESULT {
        let hovering = unsafe { (*this).state.is_hovering() };
        set_effect(effect, hovering);
        S_OK
    }

    unsafe extern "system" fn dt_drag_leave(this: *mut DropTarget) -> HRESULT {
        let state = unsafe { &(*this).state };
        state.clear_hover();
        S_OK
    }

    unsafe extern "system" fn dt_drop(
        this: *mut DropTarget,
        data_obj: *mut c_void,
        _key_state: u32,
        _pt: POINTL,
        effect: *mut u32,
    ) -> HRESULT {
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let state = unsafe { (*this).state.clone() };
            let paths = extract_paths(data_obj);
            let has_files = !paths.is_empty();
            if has_files {
                state.push_dropped(paths);
            }
            state.clear_hover();
            set_effect(effect, has_files);
        }));
        if result.is_err() {
            set_effect(effect, false);
        }
        S_OK
    }
}

#[cfg(target_os = "windows")]
pub use imp::DropTarget;
