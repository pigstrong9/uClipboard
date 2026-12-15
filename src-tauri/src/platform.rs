#[cfg(target_os = "windows")]
pub fn system_language() -> &'static str {
    use windows_sys::Win32::Globalization::GetSystemPreferredUILanguages;

    let mut count = 0u32;
    let mut chars = 0u32;
    // SAFETY: a null buffer with zero capacity is the documented way to ask for the sizes.
    let probed =
        unsafe { GetSystemPreferredUILanguages(0, &mut count, std::ptr::null_mut(), &mut chars) };
    if probed == 0 || count == 0 || chars == 0 {
        return "en-US";
    }
    let mut buffer = vec![0u16; chars as usize];
    // SAFETY: the buffer has at least the capacity the first call reported.
    let ok =
        unsafe { GetSystemPreferredUILanguages(0, &mut count, buffer.as_mut_ptr(), &mut chars) };
    if ok == 0 {
        return "en-US";
    }
    let written = (chars as usize).min(buffer.len());
    // The buffer is a run of NUL-terminated BCP-47 tags, so the first element wins.
    let preferred = String::from_utf16_lossy(&buffer[..written])
        .split('\0')
        .next()
        .unwrap_or_default()
        .to_ascii_lowercase();
    if preferred.starts_with("zh") {
        "zh-CN"
    } else {
        "en-US"
    }
}

#[cfg(not(target_os = "windows"))]
pub fn system_language() -> &'static str {
    let locale = std::env::var("LC_ALL")
        .or_else(|_| std::env::var("LANG"))
        .unwrap_or_default()
        .to_ascii_lowercase();
    if locale.starts_with("zh") {
        "zh-CN"
    } else {
        "en-US"
    }
}

#[cfg(target_os = "windows")]
fn window_class_name(hwnd: windows_sys::Win32::Foundation::HWND) -> Option<String> {
    use windows_sys::Win32::UI::WindowsAndMessaging::GetClassNameW;

    let mut buffer = [0u16; 128];
    // SAFETY: the buffer is valid for its stated length and GetClassNameW never writes
    // more than that many units; the returned length is checked before slicing.
    let len = unsafe { GetClassNameW(hwnd, buffer.as_mut_ptr(), buffer.len() as i32) };
    if len <= 0 {
        return None;
    }
    Some(String::from_utf16_lossy(&buffer[..len as usize]))
}

/// Shell windows (taskbar, start menu, desktop) can be the foreground window right after
/// the user opens the app from the tray; they must never be remembered as a paste target.
#[cfg(target_os = "windows")]
fn is_shell_window_class(class_name: &str) -> bool {
    matches!(
        class_name,
        "Shell_TrayWnd"
            | "Shell_SecondaryTrayWnd"
            | "Progman"
            | "WorkerW"
            | "NotifyIconOverflowWindow"
            | "Windows.UI.Core.CoreWindow"
            | "XamlExplorerHostIslandWindow"
    )
}

#[cfg(target_os = "windows")]
pub fn foreground_target() -> Option<isize> {
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        GetForegroundWindow, GetWindowThreadProcessId, IsWindowVisible,
    };

    // SAFETY: every call here takes window handles obtained below and only reads state;
    // a null handle is rejected before use.
    unsafe {
        let hwnd = GetForegroundWindow();
        if hwnd.is_null() || IsWindowVisible(hwnd) == 0 {
            return None;
        }
        if window_class_name(hwnd).is_some_and(|name| is_shell_window_class(&name)) {
            return None;
        }
        let mut pid = 0u32;
        GetWindowThreadProcessId(hwnd, &mut pid);
        if pid == std::process::id() {
            return None;
        }
        Some(hwnd as isize)
    }
}

#[cfg(target_os = "windows")]
pub fn focus_window(hwnd: isize) -> bool {
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        IsIconic, IsWindow, IsWindowVisible, SetForegroundWindow, ShowWindow, SW_RESTORE,
    };

    // SAFETY: `hwnd` came from foreground_target and is revalidated by IsWindow before use,
    // which is what makes a handle for a window closed since then harmless.
    unsafe {
        let target = hwnd as windows_sys::Win32::Foundation::HWND;
        if IsWindow(target) == 0 || IsWindowVisible(target) == 0 {
            return false;
        }
        // SW_RESTORE also resets a maximized window to its restored size, so only call it
        // when the target is actually minimized; otherwise just raise it.
        if IsIconic(target) != 0 {
            ShowWindow(target, SW_RESTORE);
        }
        SetForegroundWindow(target) != 0
    }
}

/// Force a window to the foreground even when Windows' foreground lock would reject a
/// plain SetForegroundWindow (e.g. re-showing a window that was just hidden, where the
/// OS still considers another process the foreground owner). Windows delivers
/// WM_MOUSEWHEEL to the foreground window, so a visible-but-inactive window ignores the
/// wheel until it is clicked.
///
/// Sharing the input queue with the foreground thread is the documented way around the
/// lock; a synthetic ALT press remains as a fallback for threads that cannot attach.
#[cfg(target_os = "windows")]
pub fn activate_window(hwnd: isize) -> bool {
    use windows_sys::Win32::Foundation::HWND;
    use windows_sys::Win32::System::Threading::{AttachThreadInput, GetCurrentThreadId};
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::{keybd_event, KEYEVENTF_KEYUP, VK_MENU};
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        BringWindowToTop, GetForegroundWindow, GetWindowThreadProcessId, IsWindow, IsWindowVisible,
        SetForegroundWindow, ShowWindow, SW_RESTORE,
    };

    // Scan code for left ALT; VK-only injection is ignored by some Windows input paths.
    const ALT_SCAN: u8 = 0x38;

    // SAFETY: `hwnd` came from the runtime and is revalidated by IsWindow. The thread ids
    // are only used to share and then release the input queue with the live foreground
    // thread; every injection is a plain key event with no pointers involved.
    unsafe {
        let target = hwnd as HWND;
        if IsWindow(target) == 0 || IsWindowVisible(target) == 0 {
            return false;
        }
        if GetForegroundWindow() == target {
            return true;
        }

        let foreground = GetForegroundWindow();
        let foreground_thread = if foreground.is_null() {
            0
        } else {
            GetWindowThreadProcessId(foreground, std::ptr::null_mut())
        };
        let current_thread = GetCurrentThreadId();
        let attached = foreground_thread != 0
            && foreground_thread != current_thread
            && AttachThreadInput(current_thread, foreground_thread, 1) != 0;

        let _ = ShowWindow(target, SW_RESTORE);
        BringWindowToTop(target);
        SetForegroundWindow(target);

        if attached {
            AttachThreadInput(current_thread, foreground_thread, 0);
        }
        if GetForegroundWindow() == target {
            return true;
        }

        // ALT down + up lifts the lock by making the activation count as user input.
        keybd_event(VK_MENU as u8, ALT_SCAN, 0, 0);
        SetForegroundWindow(target);
        keybd_event(VK_MENU as u8, ALT_SCAN, KEYEVENTF_KEYUP, 0);

        GetForegroundWindow() == target
    }
}

/// Posts `WM_CANCELMODE` once the physical ALT key is released. The ALT+V hotkey ends
/// with a lone ALT release just after the window is shown; Windows turns that into menu
/// mode, whose modal loop swallows the wheel and arrow keys until the user clicks.
/// Cancelling the mode immediately after the release leaves the window active and its
/// input intact.
#[cfg(target_os = "windows")]
pub fn cancel_alt_menu_mode(hwnd: isize) {
    use windows_sys::Win32::Foundation::HWND;
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::{GetAsyncKeyState, VK_MENU};
    use windows_sys::Win32::UI::WindowsAndMessaging::{PostMessageW, WM_CANCELMODE};

    std::thread::spawn(move || {
        let target = hwnd as HWND;
        let deadline = std::time::Instant::now() + std::time::Duration::from_millis(1500);
        while std::time::Instant::now() < deadline {
            // SAFETY: reads the process-wide key state; the window handle is only
            // posted to and does not outlive the app.
            let alt_down = unsafe { GetAsyncKeyState(VK_MENU as i32) } < 0;
            if !alt_down {
                for _ in 0..3 {
                    // SAFETY: posting a mode-cancel to our own window is harmless when
                    // no mode is active and ends the menu loop when one is.
                    unsafe {
                        PostMessageW(target, WM_CANCELMODE, 0, 0);
                    }
                    std::thread::sleep(std::time::Duration::from_millis(20));
                }
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
    });
}

/// Finds a descendant window whose class name contains `needle`, or null when
/// there is none.
///
/// # Safety
///
/// `parent` must be a window the caller is allowed to query; every child handle
/// comes from GetWindow, which only returns live children of that window.
#[cfg(target_os = "windows")]
unsafe fn find_window_child(
    parent: windows_sys::Win32::Foundation::HWND,
    needle: &str,
) -> windows_sys::Win32::Foundation::HWND {
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        GetClassNameW, GetWindow, GW_CHILD, GW_HWNDNEXT,
    };

    let mut child = GetWindow(parent, GW_CHILD);
    while !child.is_null() {
        let mut buffer = [0u16; 128];
        let len = GetClassNameW(child, buffer.as_mut_ptr(), buffer.len() as i32);
        if len > 0 {
            let class = String::from_utf16_lossy(&buffer[..len as usize]);
            if class.contains(needle) {
                return child;
            }
        }
        let nested = find_window_child(child, needle);
        if !nested.is_null() {
            return nested;
        }
        child = GetWindow(child, GW_HWNDNEXT);
    }
    std::ptr::null_mut()
}

/// True while the window still hosts a WebView2 child. The whole child tree is
/// destroyed together with the browser process, which makes the absence of the
/// child a reliable "browser process is gone" signal.
#[cfg(target_os = "windows")]
pub fn window_has_webview_child(main: isize) -> bool {
    use windows_sys::Win32::Foundation::HWND;
    // SAFETY: the handle comes from a live window of this process and is only queried.
    unsafe { !find_window_child(main as HWND, "Chrome_WidgetWin_1").is_null() }
}

/// Moves keyboard focus onto the WebView2 child window. A window can be foreground yet
/// leave the focus with the thread it was shown from, in which case keyboard input and
/// WM_MOUSEWHEEL never reach the page until the user clicks it. SetFocus only takes
/// effect once the calling thread shares the target window's input queue.
#[cfg(target_os = "windows")]
pub fn focus_webview_child(main: isize) -> bool {
    use windows_sys::Win32::Foundation::HWND;
    use windows_sys::Win32::System::Threading::{AttachThreadInput, GetCurrentThreadId};
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::{GetFocus, SetFocus};
    use windows_sys::Win32::UI::WindowsAndMessaging::GetWindowThreadProcessId;

    // SAFETY: `main` is revalidated by the caller and `find_window_child` only
    // queries live children of that window.
    unsafe {
        let target = main as HWND;
        let child = find_window_child(target, "Chrome_WidgetWin_1");
        if child.is_null() {
            return false;
        }
        let gui_thread = GetWindowThreadProcessId(target, std::ptr::null_mut());
        let current_thread = GetCurrentThreadId();
        let attached = gui_thread != 0
            && gui_thread != current_thread
            && AttachThreadInput(current_thread, gui_thread, 1) != 0;
        SetFocus(child);
        let focused = GetFocus() == child;
        if attached {
            AttachThreadInput(current_thread, gui_thread, 0);
        }
        focused
    }
}

/// Shows a balloon tip attached to the app's tray icon, the only feedback channel
/// that works when no window exists to hold a toast. Best effort: false when the
/// tray window cannot be found or the shell rejects the update.
///
/// # Safety
///
/// EnumWindows runs the callback over top-level windows of the current session;
/// the callback only reads window metadata of windows belonging to this process
/// and stores one handle into the slot passed through `lparam` for the
/// NIM_MODIFY call below.
#[cfg(target_os = "windows")]
pub fn tray_balloon(title: &str, message: &str, error: bool) -> bool {
    use windows_sys::Win32::Foundation::{HWND, LPARAM};
    use windows_sys::Win32::UI::Shell::{
        Shell_NotifyIconW, NIF_INFO, NIIF_ERROR, NIIF_INFO, NIM_MODIFY, NOTIFYICONDATAW,
        NOTIFYICONDATAW_0,
    };
    use windows_sys::Win32::UI::WindowsAndMessaging::EnumWindows;

    unsafe extern "system" fn find_tray(hwnd: HWND, lparam: LPARAM) -> i32 {
        use windows_sys::Win32::UI::WindowsAndMessaging::{
            GetClassNameW, GetWindowThreadProcessId,
        };

        let mut pid = 0u32;
        // SAFETY: reads the pid of a live top-level window.
        unsafe { GetWindowThreadProcessId(hwnd, &mut pid) };
        if pid != std::process::id() {
            return 1;
        }
        let mut buffer = [0u16; 64];
        // SAFETY: the buffer is sized for the read and stays alive for the call.
        let len = unsafe { GetClassNameW(hwnd, buffer.as_mut_ptr(), buffer.len() as i32) };
        if len > 0 && String::from_utf16_lossy(&buffer[..len as usize]).contains("tray_icon_app") {
            // SAFETY: lparam carries the pointer to the caller's local slot, which
            // outlives the synchronous EnumWindows call.
            unsafe { *(lparam as *mut isize) = hwnd as isize };
            return 0;
        }
        1
    }

    fn write_wide(buffer: &mut [u16], text: &str) {
        let chars: Vec<u16> = text.encode_utf16().take(buffer.len() - 1).collect();
        buffer[..chars.len()].copy_from_slice(&chars);
        buffer[chars.len()] = 0;
    }

    let mut found: isize = 0;
    // SAFETY: the callback only reads window metadata, writes one handle into
    // `found` and stops the enumeration.
    unsafe { EnumWindows(Some(find_tray), &mut found as *mut isize as LPARAM) };
    if found == 0 {
        return false;
    }

    let mut info = [0u16; 256];
    write_wide(&mut info, message);
    let mut info_title = [0u16; 64];
    write_wide(&mut info_title, title);

    // (hWnd, uID) must match the registered icon. This leans on tray-icon
    // internals (0.25.x): its Windows backend numbers the first icon 1 via a
    // crate-global counter and registers the message window under the class
    // name "tray_icon_app". uClipboard creates exactly one tray icon, so the
    // pair holds; a tray-icon upgrade that changes either detail will make the
    // balloon fail silently, which is the acceptable degradation here.
    let data = NOTIFYICONDATAW {
        cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
        hWnd: found as HWND,
        uID: 1,
        uFlags: NIF_INFO,
        uCallbackMessage: 0,
        hIcon: std::ptr::null_mut(),
        szTip: [0; 128],
        dwState: 0,
        dwStateMask: 0,
        szInfo: info,
        Anonymous: NOTIFYICONDATAW_0 { uTimeout: 10_000 },
        szInfoTitle: info_title,
        dwInfoFlags: if error { NIIF_ERROR } else { NIIF_INFO },
        guidItem: windows_sys::core::GUID {
            data1: 0,
            data2: 0,
            data3: 0,
            data4: [0; 8],
        },
        hBalloonIcon: std::ptr::null_mut(),
    };
    // SAFETY: the structure is fully initialized and only read by the shell.
    unsafe { Shell_NotifyIconW(NIM_MODIFY, &data) != 0 }
}

#[cfg(target_os = "windows")]
fn process_name_for_window(hwnd: windows_sys::Win32::Foundation::HWND) -> Option<String> {
    use std::path::Path;

    use windows_sys::Win32::Foundation::CloseHandle;
    use windows_sys::Win32::System::Threading::{
        OpenProcess, QueryFullProcessImageNameW, PROCESS_QUERY_LIMITED_INFORMATION,
    };
    use windows_sys::Win32::UI::WindowsAndMessaging::GetWindowThreadProcessId;

    // SAFETY: the buffer stays alive and is sized by `buffer.len()`, which is also the
    // capacity handed to the API; `size` comes back as the number of UTF-16 units written,
    // so slicing by it stays in bounds. The process handle is closed on every path.
    unsafe {
        if hwnd.is_null() {
            return None;
        }
        let mut pid = 0u32;
        GetWindowThreadProcessId(hwnd, &mut pid);
        if pid == 0 || pid == std::process::id() {
            return None;
        }
        let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if process.is_null() {
            return None;
        }
        let mut buffer = vec![0u16; 2048];
        let mut size = buffer.len() as u32;
        let ok = QueryFullProcessImageNameW(process, 0, buffer.as_mut_ptr(), &mut size);
        let _ = CloseHandle(process);
        if ok == 0 || size == 0 {
            return None;
        }
        let path = String::from_utf16_lossy(&buffer[..size as usize]);
        Path::new(&path)
            .file_name()
            .and_then(|name| name.to_str())
            .map(|name| name.to_string())
    }
}

#[cfg(target_os = "windows")]
pub fn foreground_app_name() -> Option<String> {
    use windows_sys::Win32::UI::WindowsAndMessaging::GetForegroundWindow;
    // SAFETY: takes no arguments and returns either null or a live window handle, which
    // `process_name_for_window` validates before use.
    let hwnd = unsafe { GetForegroundWindow() };
    process_name_for_window(hwnd)
}

/// Process that placed the current clipboard content, which is a better ignore-list
/// signal than whatever happens to be focused when the poll runs.
#[cfg(target_os = "windows")]
pub fn clipboard_owner_app_name() -> Option<String> {
    use windows_sys::Win32::System::DataExchange::GetClipboardOwner;
    // SAFETY: returns the clipboard owner window (possibly null); the handle is only read.
    let owner = unsafe { GetClipboardOwner() };
    process_name_for_window(owner).or_else(foreground_app_name)
}

#[cfg(not(target_os = "windows"))]
pub fn foreground_target() -> Option<isize> {
    None
}

#[cfg(target_os = "windows")]
pub fn clipboard_sequence() -> Option<u32> {
    use windows_sys::Win32::System::DataExchange::GetClipboardSequenceNumber;
    // SAFETY: takes no arguments and reads a process-wide counter.
    let sequence = unsafe { GetClipboardSequenceNumber() };
    if sequence == 0 {
        None
    } else {
        Some(sequence)
    }
}

#[cfg(target_os = "windows")]
pub fn clipboard_format_dword(name: &str) -> Option<u32> {
    use windows_sys::Win32::System::DataExchange::{
        CloseClipboard, GetClipboardData, IsClipboardFormatAvailable, OpenClipboard,
        RegisterClipboardFormatW,
    };
    use windows_sys::Win32::System::Memory::{GlobalLock, GlobalSize, GlobalUnlock};

    let wide: Vec<u16> = name.encode_utf16().chain(std::iter::once(0)).collect();
    // SAFETY: `wide` is a NUL-terminated UTF-16 buffer that outlives the call, and
    // RegisterClipboardFormatW only reads it.
    let format = unsafe { RegisterClipboardFormatW(wide.as_ptr()) };
    // SAFETY: querying a registered format id needs no clipboard access or shared state.
    if format == 0 || unsafe { IsClipboardFormatAvailable(format) } == 0 {
        return None;
    }
    let mut opened = false;
    for _ in 0..10 {
        // SAFETY: a null owner window is valid; OpenClipboard only reads the argument.
        if unsafe { OpenClipboard(std::ptr::null_mut()) } != 0 {
            opened = true;
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    if !opened {
        return None;
    }
    // SAFETY: reads clipboard data; the invariants are documented at the point of use below.
    let value = unsafe {
        let handle = GetClipboardData(format);
        if handle.is_null() {
            None
        } else {
            // SAFETY: the payload is a DWORD only by convention — any local process can
            // register data under this name — so GlobalSize is checked before the read,
            // and GlobalLock/GlobalUnlock are paired on the one path that uses the pointer.
            if GlobalSize(handle) < std::mem::size_of::<u32>() {
                None
            } else {
                let pointer = GlobalLock(handle);
                if pointer.is_null() {
                    None
                } else {
                    let value = std::ptr::read_unaligned(pointer as *const u32);
                    let _ = GlobalUnlock(handle);
                    Some(value)
                }
            }
        }
    };
    // SAFETY: the clipboard was opened above and is not held across any await or thread.
    unsafe {
        let _ = CloseClipboard();
    }
    value
}

/// Candidate names for the app the clipboard content came from, used both for the
/// ignore list (match any) and for display (first entry). Windows asks the clipboard who
/// wrote it; macOS reports a localized display name, so the bundle executable name is
/// included as well.
pub fn clipboard_owner_app_names(app: &tauri::AppHandle) -> Vec<String> {
    owner_app_names(app)
}

#[cfg(target_os = "macos")]
fn frontmost_app_names() -> Vec<String> {
    use objc2_app_kit::NSWorkspace;
    let workspace = NSWorkspace::sharedWorkspace();
    let Some(app) = workspace.frontmostApplication() else {
        return Vec::new();
    };
    let mut names = Vec::new();
    if let Some(name) = app.localizedName() {
        names.push(name.to_string());
    }
    if let Some(url) = app.executableURL() {
        if let Some(name) = url.lastPathComponent() {
            let name = name.to_string();
            if !names.iter().any(|existing| existing == &name) {
                names.push(name);
            }
        }
    }
    names
}

/// `NSWorkspace` belongs to AppKit and may only be touched from the main thread, while
/// the clipboard monitor runs on its own polling thread. The lookup is therefore handed
/// to the main thread and waited on with a small budget: a busy main thread costs a few
/// dropped ignore-list checks instead of stalling the monitor.
#[cfg(target_os = "macos")]
fn owner_app_names(app: &tauri::AppHandle) -> Vec<String> {
    use std::sync::mpsc;

    if objc2::MainThreadMarker::new().is_some() {
        return frontmost_app_names();
    }
    let (tx, rx) = mpsc::channel();
    if app
        .run_on_main_thread(move || {
            let _ = tx.send(frontmost_app_names());
        })
        .is_err()
    {
        return Vec::new();
    }
    match rx.recv_timeout(std::time::Duration::from_millis(50)) {
        Ok(names) => names,
        Err(error) => {
            log::debug!("frontmost app lookup skipped: {error}");
            Vec::new()
        }
    }
}

/// Windows knows exactly who wrote the clipboard, so the foreground app is only a
/// stand-in for when that owner window is already gone.
#[cfg(target_os = "windows")]
fn owner_app_names(_app: &tauri::AppHandle) -> Vec<String> {
    clipboard_owner_app_name().into_iter().collect()
}

#[cfg(not(any(target_os = "windows", target_os = "macos")))]
fn owner_app_names(_app: &tauri::AppHandle) -> Vec<String> {
    Vec::new()
}

/// A revision that changes whenever the system clipboard changes.
///
/// Windows has `GetClipboardSequenceNumber`; elsewhere clipboard-rs already owns the
/// platform watcher (NSPasteboard `changeCount` on macOS, XFixes events on X11), so the
/// watcher only increments a counter instead of decoding content on every poll.
#[cfg(not(target_os = "windows"))]
pub fn clipboard_sequence() -> Option<u32> {
    use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
    use std::sync::{Arc, OnceLock};
    use std::time::Duration;

    use clipboard_rs::{ClipboardHandler, ClipboardWatcher, ClipboardWatcherContext};

    struct ChangeCounter(Arc<AtomicU32>);

    impl ClipboardHandler for ChangeCounter {
        fn on_clipboard_change(&mut self) {
            self.0.fetch_add(1, Ordering::Relaxed);
        }
    }

    // `None` means the watcher could not be created; the monitor then falls back to
    // reading every poll instead of stalling with a counter that never advances.
    static WATCHER: OnceLock<Option<Arc<AtomicU32>>> = OnceLock::new();
    static WATCHER_FAILED: AtomicBool = AtomicBool::new(false);
    let counter = WATCHER.get_or_init(|| {
        let counter = Arc::new(AtomicU32::new(0));
        let mut watcher =
            ClipboardWatcherContext::new_with_interval(Duration::from_millis(150)).ok()?;
        watcher.add_handler(ChangeCounter(Arc::clone(&counter)));
        std::thread::spawn(move || {
            // `start_watch` blocks for the life of the process. Returning (or panicking,
            // e.g. when XFixes is missing) means notifications are gone, so report the
            // watcher as failed and let the monitor go back to polling.
            let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                watcher.start_watch();
            }));
            WATCHER_FAILED.store(true, Ordering::Relaxed);
        });
        Some(counter)
    });
    if WATCHER_FAILED.load(Ordering::Relaxed) {
        return None;
    }
    counter
        .as_ref()
        .map(|counter| counter.load(Ordering::Relaxed))
}

#[cfg(not(target_os = "windows"))]
pub fn clipboard_format_dword(_name: &str) -> Option<u32> {
    None
}

#[cfg(target_os = "windows")]
pub fn set_clipboard_image_png(png: &[u8]) -> bool {
    use windows_sys::Win32::Foundation::GlobalFree;
    use windows_sys::Win32::System::DataExchange::{
        CloseClipboard, EmptyClipboard, OpenClipboard, RegisterClipboardFormatW, SetClipboardData,
    };
    use windows_sys::Win32::System::Memory::{
        GlobalAlloc, GlobalLock, GlobalUnlock, GMEM_MOVEABLE, GMEM_ZEROINIT,
    };

    const HEADER_SIZE: usize = 40;
    const CF_BITMAP: u32 = 8;
    const PNG_FORMAT_NAME: &str = "PNG";
    // 2835 px/metre is the value Windows itself writes for 72 dpi bitmaps.
    const PIXELS_PER_METRE: u32 = 2835;

    let Ok(image) = crate::media::decode_image_limited(png) else {
        return false;
    };
    let rgba = image.to_rgba8();
    let (width, height) = rgba.dimensions();
    if width == 0 || height == 0 {
        return false;
    }
    let pixel_bytes = width as usize * height as usize * 4;
    // The header stores the pixel length as u32; reject sizes that would truncate it.
    if pixel_bytes > u32::MAX as usize - HEADER_SIZE {
        return false;
    }
    let total = HEADER_SIZE + pixel_bytes;
    // SAFETY: a plain allocation request; the null check below covers failure.
    let bitmap_mem = unsafe { GlobalAlloc(GMEM_MOVEABLE | GMEM_ZEROINIT, total) };
    if bitmap_mem.is_null() {
        return false;
    }
    // SAFETY: locking a block we just allocated; the null check covers a failed lock.
    let bitmap_ptr = unsafe { GlobalLock(bitmap_mem) };
    if bitmap_ptr.is_null() {
        // SAFETY: bitmap_mem came from GlobalAlloc and has not been handed to the clipboard.
        unsafe {
            let _ = GlobalFree(bitmap_mem);
        }
        return false;
    }
    // SAFETY: the block was allocated with `total` bytes and is locked for our exclusive use.
    let bitmap = unsafe { std::slice::from_raw_parts_mut(bitmap_ptr as *mut u8, total) };
    fn write_u32(buffer: &mut [u8], offset: usize, value: u32) {
        buffer[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
    }
    write_u32(bitmap, 0, HEADER_SIZE as u32);
    write_u32(bitmap, 4, width);
    write_u32(bitmap, 8, height);
    bitmap[12..14].copy_from_slice(&1u16.to_le_bytes());
    bitmap[14..16].copy_from_slice(&32u16.to_le_bytes());
    write_u32(bitmap, 20, pixel_bytes as u32);
    write_u32(bitmap, 24, PIXELS_PER_METRE);
    write_u32(bitmap, 28, PIXELS_PER_METRE);

    let source = rgba.as_raw();
    for y in 0..height as usize {
        let source_row = &source[y * width as usize * 4..(y + 1) * width as usize * 4];
        let target_start = HEADER_SIZE + (height as usize - 1 - y) * width as usize * 4;
        let target_row = &mut bitmap[target_start..target_start + width as usize * 4];
        for x in 0..width as usize {
            let pixel = &source_row[x * 4..x * 4 + 4];
            let alpha = pixel[3] as u32;
            let target = &mut target_row[x * 4..x * 4 + 4];
            target[0] = ((pixel[2] as u32 * alpha + 255 * (255 - alpha)) / 255) as u8;
            target[1] = ((pixel[1] as u32 * alpha + 255 * (255 - alpha)) / 255) as u8;
            target[2] = ((pixel[0] as u32 * alpha + 255 * (255 - alpha)) / 255) as u8;
            target[3] = 255;
        }
    }
    // SAFETY: matches the GlobalLock taken above, before any ownership transfer.
    unsafe {
        let _ = GlobalUnlock(bitmap_mem);
    }

    let mut opened = false;
    for _ in 0..10 {
        // SAFETY: a null owner window is valid.
        if unsafe { OpenClipboard(std::ptr::null_mut()) } != 0 {
            opened = true;
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    if !opened {
        // SAFETY: the block was never handed to the clipboard, so we still own it.
        unsafe {
            let _ = GlobalFree(bitmap_mem);
        }
        return false;
    }
    // SAFETY: the clipboard is open on this thread and closed again below.
    unsafe {
        let _ = EmptyClipboard();
    }
    // SAFETY: the clipboard is open and bitmap_mem is an unlocked global block. On success
    // SetClipboardData consumes the block, so only the failure path may still free it.
    let bitmap_ok = !unsafe { SetClipboardData(CF_BITMAP, bitmap_mem) }.is_null();

    let png_format = {
        let name: Vec<u16> = PNG_FORMAT_NAME
            .encode_utf16()
            .chain(std::iter::once(0))
            .collect();
        // SAFETY: `name` is NUL-terminated and lives until RegisterClipboardFormatW returns.
        unsafe { RegisterClipboardFormatW(name.as_ptr()) }
    };
    if png_format != 0 && !png.is_empty() {
        // SAFETY: png is non-empty here, so the requested size is never zero.
        let png_mem = unsafe { GlobalAlloc(GMEM_MOVEABLE, png.len()) };
        if !png_mem.is_null() {
            // SAFETY: locking a block we just allocated.
            let png_ptr = unsafe { GlobalLock(png_mem) };
            if png_ptr.is_null() {
                // SAFETY: still owned, never passed to the clipboard.
                unsafe {
                    let _ = GlobalFree(png_mem);
                }
            } else {
                // SAFETY: both buffers are `png.len()` bytes and do not overlap.
                unsafe {
                    std::ptr::copy_nonoverlapping(png.as_ptr(), png_ptr as *mut u8, png.len());
                    let _ = GlobalUnlock(png_mem);
                }
                // SAFETY: clipboard still open; a null return means the block was not consumed.
                if unsafe { SetClipboardData(png_format, png_mem) }.is_null() {
                    // SAFETY: the transfer failed, so this block is still ours to free.
                    unsafe {
                        let _ = GlobalFree(png_mem);
                    }
                }
            }
        }
    }

    // SAFETY: paired with the OpenClipboard above.
    unsafe {
        let _ = CloseClipboard();
    }
    if !bitmap_ok {
        // SAFETY: SetClipboardData failed, so bitmap_mem was not consumed by the system.
        unsafe {
            let _ = GlobalFree(bitmap_mem);
        }
    }
    bitmap_ok
}

#[cfg(target_os = "windows")]
pub fn send_paste_keys() -> bool {
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
        SendInput, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT, KEYEVENTF_KEYUP, VK_CONTROL, VK_V,
    };

    fn key(vk: u16, up: bool) -> INPUT {
        INPUT {
            r#type: INPUT_KEYBOARD,
            Anonymous: INPUT_0 {
                ki: KEYBDINPUT {
                    wVk: vk,
                    wScan: 0,
                    dwFlags: if up { KEYEVENTF_KEYUP } else { 0 },
                    time: 0,
                    dwExtraInfo: 0,
                },
            },
        }
    }

    let size = std::mem::size_of::<INPUT>() as i32;
    // SAFETY: each array outlives its SendInput call, the count matches the array length,
    // and `size` is the real size_of::<INPUT>() the API requires.
    unsafe {
        let control_down = [key(VK_CONTROL, false)];
        if SendInput(1, control_down.as_ptr(), size) != 1 {
            return false;
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
        let v_press = [key(VK_V, false), key(VK_V, true)];
        let v_ok = SendInput(2, v_press.as_ptr(), size) == 2;
        std::thread::sleep(std::time::Duration::from_millis(20));
        // Always release Ctrl, otherwise the target app keeps the modifier stuck.
        let control_up = [key(VK_CONTROL, true)];
        let released = SendInput(1, control_up.as_ptr(), size) == 1;
        v_ok && released
    }
}

/// macOS synthesizes `Cmd+V` through the accessibility API, which the user must allow
/// explicitly. `None` means the platform has no such permission model.
#[cfg(target_os = "macos")]
pub fn accessibility_trusted() -> Option<bool> {
    #[link(name = "ApplicationServices", kind = "framework")]
    extern "C" {
        fn AXIsProcessTrusted() -> u8;
    }
    // SAFETY: the function takes no arguments and only reads the process trust state.
    Some(unsafe { AXIsProcessTrusted() != 0 })
}

#[cfg(not(target_os = "macos"))]
pub fn accessibility_trusted() -> Option<bool> {
    None
}

#[cfg(target_os = "macos")]
pub fn open_accessibility_settings() -> bool {
    std::process::Command::new("open")
        .arg("x-apple.systempreferences:com.apple.preference.security?Privacy_Accessibility")
        .spawn()
        .is_ok()
}

#[cfg(not(target_os = "macos"))]
pub fn open_accessibility_settings() -> bool {
    false
}

/// Asks macOS to grant Accessibility access. The system dialog is what registers
/// uClipboard in the Accessibility list, so this is the only way to make the app
/// visible there; `AXIsProcessTrusted` alone never prompts.
#[cfg(target_os = "macos")]
pub fn request_accessibility_access() -> bool {
    type CfRef = *const std::ffi::c_void;

    #[link(name = "ApplicationServices", kind = "framework")]
    extern "C" {
        fn AXIsProcessTrustedWithOptions(options: CfRef) -> u8;
        static kAXTrustedCheckOptionPrompt: CfRef;
    }
    #[link(name = "CoreFoundation", kind = "framework")]
    extern "C" {
        static kCFBooleanTrue: CfRef;
        static kCFTypeDictionaryKeyCallBacks: u8;
        static kCFTypeDictionaryValueCallBacks: u8;
        fn CFDictionaryCreate(
            allocator: CfRef,
            keys: *const CfRef,
            values: *const CfRef,
            num_values: isize,
            key_callbacks: *const std::ffi::c_void,
            value_callbacks: *const std::ffi::c_void,
        ) -> CfRef;
        fn CFRelease(value: CfRef);
    }

    // SAFETY: the constants are process-wide singletons; the dictionary only borrows
    // them and is released before returning.
    unsafe {
        let keys = [kAXTrustedCheckOptionPrompt];
        let values = [kCFBooleanTrue];
        let options = CFDictionaryCreate(
            std::ptr::null(),
            keys.as_ptr(),
            values.as_ptr(),
            1,
            std::ptr::addr_of!(kCFTypeDictionaryKeyCallBacks).cast(),
            std::ptr::addr_of!(kCFTypeDictionaryValueCallBacks).cast(),
        );
        let trusted = AXIsProcessTrustedWithOptions(options) != 0;
        if !options.is_null() {
            CFRelease(options);
        }
        trusted
    }
}

#[cfg(not(target_os = "macos"))]
pub fn request_accessibility_access() -> bool {
    false
}

/// True when the running system is at least `major.minor`.
///
/// The objc2 bindings and the `extern "C"` declarations below carry no availability
/// information, so an API newer than the system in use is either an unknown selector or
/// a missing symbol at process start. Every such call is guarded by this.
#[cfg(target_os = "macos")]
fn macos_at_least(major: isize, minor: isize) -> bool {
    use objc2_foundation::NSProcessInfo;

    let version = NSProcessInfo::processInfo().operatingSystemVersion();
    version.majorVersion > major || (version.majorVersion == major && version.minorVersion >= minor)
}

/// Screen recording permission, required by the region screenshot capture. `None`
/// means the platform has no such permission model.
#[cfg(target_os = "macos")]
pub fn screen_capture_trusted() -> Option<bool> {
    // `CGPreflightScreenCaptureAccess` arrived with macOS 11.
    if !macos_at_least(11, 0) {
        return None;
    }
    #[link(name = "CoreGraphics", kind = "framework")]
    extern "C" {
        fn CGPreflightScreenCaptureAccess() -> u8;
    }
    // SAFETY: the function takes no arguments and only reads the permission state.
    Some(unsafe { CGPreflightScreenCaptureAccess() != 0 })
}

#[cfg(not(target_os = "macos"))]
pub fn screen_capture_trusted() -> Option<bool> {
    None
}

/// Triggers the system screen recording prompt. macOS only shows it once per app, so
/// this is best-effort after the user already declined.
#[cfg(target_os = "macos")]
pub fn request_screen_capture_access() -> bool {
    // `CGRequestScreenCaptureAccess` arrived with macOS 10.15.
    if !macos_at_least(10, 15) {
        return false;
    }
    #[link(name = "CoreGraphics", kind = "framework")]
    extern "C" {
        fn CGRequestScreenCaptureAccess() -> u8;
    }
    // SAFETY: the function takes no arguments and only reads the permission state.
    unsafe { CGRequestScreenCaptureAccess() != 0 }
}

#[cfg(not(target_os = "macos"))]
pub fn request_screen_capture_access() -> bool {
    false
}

#[cfg(target_os = "macos")]
pub fn open_screen_recording_settings() -> bool {
    std::process::Command::new("open")
        .arg("x-apple.systempreferences:com.apple.preference.security?Privacy_ScreenCapture")
        .spawn()
        .is_ok()
}

#[cfg(not(target_os = "macos"))]
pub fn open_screen_recording_settings() -> bool {
    false
}

/// Places the capture overlay by setting the NSWindow frame directly. Going through
/// `set_position` round-trips tao's own physical/logical conversion, which mangles
/// coordinates on multi-display Retina setups. Coordinates are screen points measured
/// from the top-left of the main display, the same space the capture reports.
#[cfg(target_os = "macos")]
pub fn place_overlay(window: &tauri::WebviewWindow, x: f64, y: f64, width: f64, height: f64) {
    use objc2::MainThreadMarker;
    use objc2_app_kit::{NSScreen, NSWindow};
    use objc2_foundation::{NSPoint, NSRect, NSSize};

    let Ok(ns_window) = window.ns_window() else {
        return;
    };
    if ns_window.is_null() {
        return;
    }
    let Some(mtm) = MainThreadMarker::new() else {
        log::warn!("place_overlay skipped: not on the main thread");
        return;
    };
    // AppKit's origin is the bottom-left corner of the primary screen, whose frame starts
    // at (0, 0). Falling back to the first screen keeps the overlay from being placed
    // against a zero height, which would put it entirely off screen.
    let frames: Vec<NSRect> = NSScreen::screens(mtm)
        .iter()
        .map(|screen| screen.frame())
        .collect();
    let Some(primary_height) = frames
        .iter()
        .find(|frame| frame.origin.x == 0.0 && frame.origin.y == 0.0)
        .or_else(|| frames.first())
        .map(|frame| frame.size.height)
        .filter(|height| *height > 0.0)
    else {
        log::warn!("place_overlay skipped: no usable screen frame");
        return;
    };
    let rect = NSRect::new(
        NSPoint::new(x, primary_height - y - height),
        NSSize::new(width, height),
    );
    // SAFETY: the window is owned by tao and this runs on the main thread.
    unsafe {
        let ns_window = &*(ns_window as *mut NSWindow);
        ns_window.setFrame_display(rect, true);
    }
}

#[cfg(not(target_os = "macos"))]
pub fn place_overlay(_window: &tauri::WebviewWindow, _x: f64, _y: f64, _w: f64, _h: f64) {}

/// Opens a directory in the platform file manager.
pub fn open_path(path: &std::path::Path) -> bool {
    #[cfg(target_os = "windows")]
    {
        std::process::Command::new("explorer")
            .arg(path)
            .spawn()
            .is_ok()
    }
    #[cfg(target_os = "macos")]
    {
        std::process::Command::new("open").arg(path).spawn().is_ok()
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        std::process::Command::new("xdg-open")
            .arg(path)
            .spawn()
            .is_ok()
    }
}

/// Opens a URL in the user's default browser.
pub fn open_url(url: &str) -> bool {
    #[cfg(target_os = "windows")]
    {
        std::process::Command::new("cmd")
            .args(["/C", "start", "", url])
            .spawn()
            .is_ok()
    }
    #[cfg(target_os = "macos")]
    {
        std::process::Command::new("open").arg(url).spawn().is_ok()
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        std::process::Command::new("xdg-open")
            .arg(url)
            .spawn()
            .is_ok()
    }
}

/// tao only calls `activateIgnoringOtherApps:`, which macOS 14+ ignores, so a panel that
/// is shown from a background hotkey never becomes key and keystrokes keep going to the
/// previous app. Route activation through the modern API. Must run on the main thread.
#[cfg(target_os = "macos")]
pub fn activate_app() {
    use objc2::MainThreadMarker;
    use objc2_app_kit::{NSApplication, NSApplicationActivationOptions, NSRunningApplication};
    let Some(mtm) = MainThreadMarker::new() else {
        log::warn!("activate_app skipped: not on the main thread");
        return;
    };
    let app = NSApplication::sharedApplication(mtm);
    // `-[NSApplication activate]` is newer than the rest of this function; sending it to
    // an AppKit that has never heard of it aborts the process.
    if macos_at_least(14, 0) {
        app.activate();
    }
    #[allow(deprecated)]
    app.activateIgnoringOtherApps(true);
    let current = NSRunningApplication::currentApplication();
    #[allow(deprecated)]
    current.activateWithOptions(
        NSApplicationActivationOptions::ActivateAllWindows
            | NSApplicationActivationOptions::ActivateIgnoringOtherApps,
    );
}

/// Makes the WKWebView the window's first responder. A window that only became key
/// through `makeKeyAndOrderFront` keeps the responder chain on the content view, so
/// keyboard events never reach the page until the user clicks inside it. Must run on
/// the main thread.
#[cfg(target_os = "macos")]
pub fn focus_webview(window: &tauri::WebviewWindow) {
    use objc2_app_kit::NSWindow;
    use objc2_web_kit::WKWebView;

    let Ok(ns_window) = window.ns_window() else {
        return;
    };
    if ns_window.is_null() {
        return;
    }
    // SAFETY: `ns_window` points at the live NSWindow tao owns for this window and is
    // only read here, on the main thread.
    unsafe {
        let ns_window = &*(ns_window as *mut NSWindow);
        let Some(content) = ns_window.contentView() else {
            return;
        };
        for view in content.subviews().iter() {
            if view.downcast_ref::<WKWebView>().is_some() {
                let _ = ns_window.makeFirstResponder(Some(&view));
                return;
            }
        }
        let _ = ns_window.makeFirstResponder(Some(&content));
    }
}

#[cfg(not(target_os = "macos"))]
pub fn focus_webview(_window: &tauri::WebviewWindow) {}

#[cfg(not(target_os = "macos"))]
pub fn activate_app() {}

/// Deactivates the whole application (not just a window) before synthesizing Cmd+V, so
/// the keystroke goes to the app the user was working in. Must run on the main thread.
#[cfg(target_os = "macos")]
pub fn hide_app() {
    use objc2::MainThreadMarker;
    use objc2_app_kit::NSApplication;
    if let Some(mtm) = MainThreadMarker::new() {
        let app = NSApplication::sharedApplication(mtm);
        app.hide(None);
    }
}

/// Brings the application back after a transfer-window paste.
#[cfg(target_os = "macos")]
pub fn show_app() {
    use objc2::MainThreadMarker;
    use objc2_app_kit::NSApplication;
    if let Some(mtm) = MainThreadMarker::new() {
        let app = NSApplication::sharedApplication(mtm);
        app.unhide(None);
        activate_app();
    }
}

#[cfg(all(test, target_os = "windows"))]
mod tests {
    use super::is_shell_window_class;

    #[test]
    fn rejects_shell_windows_as_paste_targets() {
        assert!(is_shell_window_class("Shell_TrayWnd"));
        assert!(is_shell_window_class("Progman"));
        assert!(is_shell_window_class("Windows.UI.Core.CoreWindow"));
        assert!(!is_shell_window_class("Notepad"));
        assert!(!is_shell_window_class("Chrome_WidgetWin_1"));
    }
}
