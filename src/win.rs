//! Small Win32 helpers.

use std::os::windows::process::CommandExt;
use std::path::Path;
use std::ptr::{null, null_mut};

use windows_sys::Win32::Foundation::{GlobalFree, POINT};
use windows_sys::Win32::System::DataExchange::{CloseClipboard, EmptyClipboard, OpenClipboard, SetClipboardData};
use windows_sys::Win32::System::JobObjects::{
    AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
    JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectExtendedLimitInformation, SetInformationJobObject,
};
use windows_sys::Win32::System::Memory::{GMEM_MOVEABLE, GMEM_ZEROINIT, GlobalAlloc, GlobalLock, GlobalUnlock};
use windows_sys::Win32::System::Threading::GetCurrentProcess;
use windows_sys::Win32::UI::Shell::{DROPFILES, SHCNE_ASSOCCHANGED, SHCNF_IDLIST, SHChangeNotify};
use windows_sys::Win32::UI::WindowsAndMessaging::{MB_ICONERROR, MessageBoxW};

const CF_HDROP: u32 = 15;

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

pub fn error_box(text: &str) {
    unsafe {
        MessageBoxW(null_mut(), wide(text).as_ptr(), wide(crate::paths::APP).as_ptr(), MB_ICONERROR);
    }
}

/// Windows' own "Animation effects" switch (Settings → Accessibility → Visual effects).
pub fn animations_enabled() -> bool {
    use windows_sys::Win32::UI::WindowsAndMessaging::{SPI_GETCLIENTAREAANIMATION, SystemParametersInfoW};
    #[cfg(feature = "preview")]
    if crate::preview::still() {
        return false;
    }
    let mut on: i32 = 1;
    let ok = unsafe { SystemParametersInfoW(SPI_GETCLIENTAREAANIMATION, 0, &mut on as *mut i32 as *mut _, 0) };
    ok == 0 || on != 0
}

/// Gives the window its icon drawn at the exact sizes Windows asks for at this display scale
/// (title bar and taskbar), so nothing gets shrunk.
pub fn set_window_icons(hwnd: *mut core::ffi::c_void) {
    use windows_sys::Win32::UI::HiDpi::{GetDpiForWindow, GetSystemMetricsForDpi};
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        CreateIconFromResourceEx, ICON_BIG, ICON_SMALL, SM_CXICON, SM_CXSMICON, SendMessageW, WM_SETICON,
    };
    const ICON_VERSION: u32 = 0x0003_0000;
    unsafe {
        let dpi = GetDpiForWindow(hwnd);
        for (slot, metric) in [(ICON_SMALL, SM_CXSMICON), (ICON_BIG, SM_CXICON)] {
            let size = GetSystemMetricsForDpi(metric, dpi);
            let bytes = crate::icon::window_icon(size.max(16) as u32);
            let icon = CreateIconFromResourceEx(bytes.as_ptr(), bytes.len() as u32, 1, ICON_VERSION, size, size, 0);
            if !icon.is_null() {
                SendMessageW(hwnd, WM_SETICON, slot as usize, icon as isize);
            }
        }
    }
}

/// Opts out of legacy injection (global window hooks, AppInit DLLs). Overlays like RivaTuner /
/// MSI Afterburner use these to draw FPS counters into anything that renders with the GPU,
/// which is wrong for a small utility window. Must run before any window is created.
pub fn block_overlay_injection() {
    use windows_sys::Win32::System::Threading::{ProcessExtensionPointDisablePolicy, SetProcessMitigationPolicy};
    const DISABLE_EXTENSION_POINTS: u32 = 1;
    unsafe {
        SetProcessMitigationPolicy(
            ProcessExtensionPointDisablePolicy,
            &DISABLE_EXTENSION_POINTS as *const u32 as *const _,
            std::mem::size_of::<u32>(),
        );
    }
}

/// Puts the process (and every ffmpeg it spawns) in a job that dies with us,
/// so closing the window never leaves a stray encoder running.
pub fn kill_children_on_exit() {
    unsafe {
        let job = CreateJobObjectW(null(), null());
        if job.is_null() {
            return;
        }
        let mut info: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = std::mem::zeroed();
        info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
        SetInformationJobObject(
            job,
            JobObjectExtendedLimitInformation,
            &info as *const _ as *const _,
            std::mem::size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
        );
        AssignProcessToJobObject(job, GetCurrentProcess());
        // The handle is intentionally leaked: the job lives exactly as long as this process.
    }
}

/// Blends the native frame into the window: dark caption in our background color, rounded corners
/// and a hairline border, or none (Windows 11; ignored on older versions).
pub fn style_frame(hwnd: *mut core::ffi::c_void, caption: u8, border: Option<u8>, text: u8) {
    use windows_sys::Win32::Graphics::Dwm::DwmSetWindowAttribute;
    const DARK_MODE: u32 = 20;
    const CORNERS: u32 = 33;
    const BORDER_COLOR: u32 = 34;
    const NO_BORDER: u32 = 0xFFFF_FFFE;
    const CAPTION_COLOR: u32 = 35;
    const TEXT_COLOR: u32 = 36;
    let rgb = |g: u8| g as u32 | (g as u32) << 8 | (g as u32) << 16;
    let set = |attr: u32, value: u32| unsafe {
        DwmSetWindowAttribute(hwnd, attr, &value as *const u32 as *const _, 4);
    };
    set(DARK_MODE, 1);
    set(CORNERS, 2);
    set(BORDER_COLOR, border.map_or(NO_BORDER, rgb));
    set(CAPTION_COLOR, rgb(caption));
    set(TEXT_COLOR, rgb(text));
}

pub fn notify_associations_changed() {
    unsafe { SHChangeNotify(SHCNE_ASSOCCHANGED as _, SHCNF_IDLIST, null(), null()) };
}

pub fn show_in_folder(path: &Path) {
    let _ = std::process::Command::new("explorer.exe").raw_arg(format!("/select,\"{}\"", path.display())).spawn();
}

/// Copies the file itself (like Ctrl+C in Explorer) so it can be pasted straight into Discord.
pub fn copy_file_to_clipboard(path: &Path) -> bool {
    let path_w = wide(&path.display().to_string());
    let header = std::mem::size_of::<DROPFILES>();
    // Path list is double-null terminated.
    let bytes = header + (path_w.len() + 1) * 2;
    unsafe {
        let hmem = GlobalAlloc(GMEM_MOVEABLE | GMEM_ZEROINIT, bytes);
        if hmem.is_null() {
            return false;
        }
        let ptr = GlobalLock(hmem) as *mut u8;
        if ptr.is_null() {
            GlobalFree(hmem);
            return false;
        }
        let df = DROPFILES { pFiles: header as u32, pt: POINT { x: 0, y: 0 }, fNC: 0, fWide: 1 };
        std::ptr::write_unaligned(ptr as *mut DROPFILES, df);
        std::ptr::copy_nonoverlapping(path_w.as_ptr(), ptr.add(header) as *mut u16, path_w.len());
        GlobalUnlock(hmem);

        if OpenClipboard(null_mut()) == 0 {
            GlobalFree(hmem);
            return false;
        }
        EmptyClipboard();
        let ok = !SetClipboardData(CF_HDROP, hmem).is_null();
        CloseClipboard();
        if !ok {
            GlobalFree(hmem);
        }
        ok
    }
}
