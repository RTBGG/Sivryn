//! What Sivryn leaves behind when something goes wrong: a log file of the
//! current run (`%LOCALAPPDATA%\Sivryn\sivryn.log`, the run before in
//! `sivryn.old.log`), crash reports in `crash.log` (Rust panics and native
//! crashes alike), and a message box when Sivryn fails before its window
//! appeared, so a failed start isn't just a spinning cursor.
//!
//! Release builds have no console: without these, a start that dies early
//! leaves no trace at all.

use std::io::Write;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, OnceLock};

use tracing_subscriber::EnvFilter;
use tracing_subscriber::fmt::MakeWriter;

use crate::i18n::t;

/// A graphics probe runs independently of the real client and its log.
static GPU_TEST: AtomicBool = AtomicBool::new(false);
static STARTUP_DIALOG: AtomicBool = AtomicBool::new(false);
static LOG_DIR: OnceLock<PathBuf> = OnceLock::new();

// wgpu-core logs the compatible adapters (in preference order) and rejected
// adapters here. Other wgpu debug targets also log every frame.
const LOG_FILTER: &str = "warn,sivryn_desktop=info,sivryn_media=info,sivryn_client_core=info,wgpu_context=info,\
     anyrender_vello=info,wgpu_core::instance=debug";

/// `%LOCALAPPDATA%\Sivryn` (or the temp directory).
fn dir() -> &'static std::path::Path {
    LOG_DIR.get().expect("log directory initialized before crash hooks")
}

fn open_log(root: &std::path::Path, gpu_test: bool, rotate: bool) -> std::io::Result<std::fs::File> {
    std::fs::create_dir_all(root)?;
    let path = root.join(if gpu_test { "gpu-test.log" } else { "sivryn.log" });
    if rotate {
        let old = if gpu_test { "gpu-test.old.log" } else { "sivryn.old.log" };
        let _ = std::fs::rename(&path, root.join(old));
    }
    std::fs::OpenOptions::new().create(true).append(true).open(path)
}

/// Logs to stdout and the log file, and records crashes. Call first.
pub fn init(gpu_test: bool) {
    GPU_TEST.store(gpu_test, Ordering::Relaxed);
    // A second start (handing over to the running Sivryn) appends its few
    // lines to that one's log instead of moving it away.
    let rotate = gpu_test || !another_instance_runs();
    let mut root =
        std::env::var_os("LOCALAPPDATA").map(PathBuf::from).unwrap_or_else(std::env::temp_dir).join("Sivryn");
    let file = open_log(&root, gpu_test, rotate).or_else(|_| {
        root = std::env::temp_dir().join("Sivryn");
        open_log(&root, gpu_test, rotate)
    });
    let _ = LOG_DIR.set(root);
    let file = file.ok().map(Mutex::new);
    let filter = if gpu_test {
        EnvFilter::new(LOG_FILTER)
    } else {
        EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new(LOG_FILTER))
    };
    tracing_subscriber::fmt()
        .with_env_filter(filter)
        .with_ansi(false)
        .with_writer(Tee(file.map(|f| &*Box::leak(Box::new(f)))))
        .init();
    install_panic_hook();
    #[cfg(windows)]
    imp::install_exception_filter();
    tracing::info!(
        version = env!("CARGO_PKG_VERSION"),
        os = %os_version(),
        pid = std::process::id(),
        gpu_test,
        // Never log raw command-line arguments. They may include invite links.
        autostart = crate::autostart::launched_at_sign_in(),
        "starting"
    );
}

#[cfg(windows)]
pub use imp::graphics;
#[cfg(not(windows))]
pub fn graphics() -> Vec<(String, String)> {
    Vec::new()
}

/// Record the display-driving GPU before loading any wgpu backend. This can
/// differ from the GPU that renders the window on a hybrid laptop.
pub fn log_displays() {
    #[cfg(windows)]
    imp::log_displays();
}

fn crash_header() -> String {
    format!(
        "--- sivryn-desktop {} crashed (unix time {}, pid {}, gpu_test {}, first_frame_presented {})",
        env!("CARGO_PKG_VERSION"),
        unix_time(),
        std::process::id(),
        GPU_TEST.load(Ordering::Relaxed),
        wgpu_context::first_frame_presented()
    )
}

/// Tells the user that Sivryn couldn't start, with `reason` and where the log is.
pub fn startup_failed(reason: &str) {
    tracing::error!(reason, "start failed");
    if GPU_TEST.load(Ordering::Relaxed) || STARTUP_DIALOG.swap(true, Ordering::Relaxed) {
        return;
    }
    let text = format!("{}\n\n{reason}\n\n{} {}", t("startup.failed"), t("startup.log_hint"), dir().display());
    message_box(t("startup.failed_title"), &text);
}

pub fn message_box(title: &str, text: &str) {
    #[cfg(windows)]
    imp::message_box(title, text);
    #[cfg(not(windows))]
    eprintln!("{title}: {text}");
}

/// Writes every log line to stdout and the log file.
struct Tee(Option<&'static Mutex<std::fs::File>>);

impl<'a> MakeWriter<'a> for Tee {
    type Writer = TeeWriter;

    fn make_writer(&'a self) -> Self::Writer {
        TeeWriter(self.0)
    }
}

struct TeeWriter(Option<&'static Mutex<std::fs::File>>);

impl Write for TeeWriter {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        let _ = std::io::stdout().write_all(buf);
        if let Some(file) = self.0 {
            // Written right away: the next moment may be a crash.
            let _ = file.lock().unwrap_or_else(|e| e.into_inner()).write_all(buf);
        }
        Ok(buf.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

fn append_crash_report(report: &str) {
    let path = dir().join("crash.log");
    if let Ok(mut file) = std::fs::OpenOptions::new().create(true).append(true).open(path) {
        let _ = file.write_all(report.as_bytes());
    }
}

fn unix_time() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

fn install_panic_hook() {
    let default_hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let report = format!("{}\n{info}\n{}\n", crash_header(), std::backtrace::Backtrace::force_capture());
        append_crash_report(&report);
        tracing::error!("{info}");
        default_hook(info);
        if !wgpu_context::first_frame_presented() {
            let reason = info
                .payload()
                .downcast_ref::<&str>()
                .map(|s| s.to_string())
                .or_else(|| info.payload().downcast_ref::<String>().cloned())
                .unwrap_or_else(|| info.to_string());
            startup_failed(&reason);
        }
    }));
}

/// Whether a Sivryn already runs (its single-instance mutex exists, see `tray.rs`).
fn another_instance_runs() -> bool {
    #[cfg(windows)]
    return imp::another_instance_runs();
    #[cfg(not(windows))]
    false
}

pub fn os_version() -> String {
    #[cfg(windows)]
    return imp::os_version();
    #[cfg(not(windows))]
    std::env::consts::OS.to_owned()
}

#[cfg(windows)]
mod imp {
    use windows::Win32::Foundation::HWND;
    use windows::Win32::System::Diagnostics::Debug::{
        EXCEPTION_CONTINUE_SEARCH, EXCEPTION_POINTERS, SetUnhandledExceptionFilter,
    };
    use windows::Win32::UI::WindowsAndMessaging::{MB_ICONERROR, MB_OK, MB_SETFOREGROUND, MessageBoxW};
    use windows::core::PCWSTR;

    use super::{append_crash_report, crash_header};

    pub fn graphics() -> Vec<(String, String)> {
        use windows::Win32::Graphics::Gdi::{DISPLAY_DEVICEW, EnumDisplayDevicesW};
        use windows::Win32::System::Registry::{HKEY_LOCAL_MACHINE, RRF_RT_REG_SZ, RegGetValueW};
        let mut result = Vec::new();
        for index in 0.. {
            let mut display = DISPLAY_DEVICEW { cb: size_of::<DISPLAY_DEVICEW>() as u32, ..Default::default() };
            // SAFETY: null selects adapters, the output struct is sized and writable.
            if !unsafe { EnumDisplayDevicesW(PCWSTR::null(), index, &mut display, 0) }.as_bool() {
                break;
            }
            let key = String::from_utf16_lossy(&display.DeviceKey);
            let Some(subkey) = key.trim_end_matches('\0').strip_prefix(r"\Registry\Machine\") else { continue };
            let path = wide(subkey);
            let mut version = [0u16; 64];
            let mut size = size_of_val(&version) as u32;
            // SAFETY: read a single string from the local display driver's key.
            let ok = unsafe {
                RegGetValueW(
                    HKEY_LOCAL_MACHINE,
                    PCWSTR(path.as_ptr()),
                    windows::core::w!("DriverVersion"),
                    RRF_RT_REG_SZ,
                    None,
                    Some(version.as_mut_ptr().cast()),
                    Some(&mut size),
                )
            }
            .is_ok();
            let version = String::from_utf16_lossy(&version);
            let version = version.trim_end_matches('\0');
            let version = if ok && version.bytes().all(|b| b.is_ascii_digit() || b == b'.') { version } else { "" };
            let model = String::from_utf16_lossy(&display.DeviceString);
            let entry = (model.trim_end_matches('\0').to_owned(), version.to_owned());
            if !result.contains(&entry) {
                result.push(entry);
            }
        }
        result
    }

    pub fn log_displays() {
        use windows::Win32::Graphics::Gdi::{
            DISPLAY_DEVICE_ATTACHED_TO_DESKTOP, DISPLAY_DEVICE_PRIMARY_DEVICE, DISPLAY_DEVICEW, EnumDisplayDevicesW,
        };
        for index in 0.. {
            let mut display = DISPLAY_DEVICEW { cb: size_of::<DISPLAY_DEVICEW>() as u32, ..Default::default() };
            // SAFETY: null selects display adapters. The output structure is sized and writable.
            if !unsafe { EnumDisplayDevicesW(PCWSTR::null(), index, &mut display, 0) }.as_bool() {
                break;
            }
            if display.StateFlags.contains(DISPLAY_DEVICE_ATTACHED_TO_DESKTOP) {
                let name = String::from_utf16_lossy(&display.DeviceString);
                let primary = display.StateFlags.contains(DISPLAY_DEVICE_PRIMARY_DEVICE);
                tracing::info!(gpu = name.trim_end_matches('\0'), primary, "Windows display output");
            }
        }
    }

    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    pub fn message_box(title: &str, text: &str) {
        let (title, text) = (wide(title), wide(text));
        // SAFETY: NUL-terminated strings that outlive the call.
        unsafe {
            MessageBoxW(
                None::<HWND>,
                PCWSTR(text.as_ptr()),
                PCWSTR(title.as_ptr()),
                MB_OK | MB_ICONERROR | MB_SETFOREGROUND,
            );
        }
    }

    /// Native crashes (e.g. in a graphics driver) skip the panic hook: write
    /// what is known to `crash.log`, tell the user if there's no window yet,
    /// and let Windows Error Reporting go on.
    pub fn install_exception_filter() {
        unsafe extern "system" fn filter(info: *const EXCEPTION_POINTERS) -> i32 {
            // SAFETY: Windows passes valid exception pointers to the filter.
            let (code, address) = unsafe {
                info.as_ref()
                    .and_then(|i| i.ExceptionRecord.as_ref())
                    .map_or((0, 0), |r| (r.ExceptionCode.0 as u32, r.ExceptionAddress as usize))
            };
            let module = module_of(address);
            append_crash_report(&format!(
                "{}: native exception {code:#010x} at {address:#x} in {module}\n",
                crash_header(),
            ));
            if !wgpu_context::first_frame_presented() {
                super::startup_failed(&format!("Exception {code:#010x} in {module}"));
            }
            // Windows Error Reporting takes it from here.
            EXCEPTION_CONTINUE_SEARCH
        }
        // SAFETY: installs a process-wide filter function with the right signature.
        unsafe {
            SetUnhandledExceptionFilter(Some(filter));
        }
    }

    /// The file name of the module containing `address` (e.g. a driver DLL).
    fn module_of(address: usize) -> String {
        use windows::Win32::Foundation::HMODULE;
        use windows::Win32::System::LibraryLoader::{
            GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS, GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT, GetModuleFileNameW,
            GetModuleHandleExW,
        };
        let mut module = HMODULE::default();
        let mut name = [0u16; 260];
        // SAFETY: looks up the module of an address without changing its refcount.
        let len = unsafe {
            if GetModuleHandleExW(
                GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS | GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT,
                PCWSTR(address as *const u16),
                &mut module,
            )
            .is_err()
            {
                return "an unknown module".into();
            }
            GetModuleFileNameW(Some(module), &mut name)
        };
        let path = String::from_utf16_lossy(&name[..len as usize]);
        path.rsplit('\\').next().unwrap_or(&path).to_owned()
    }

    pub fn another_instance_runs() -> bool {
        use windows::Win32::Foundation::CloseHandle;
        use windows::Win32::System::Threading::{OpenMutexW, SYNCHRONIZATION_SYNCHRONIZE};
        // SAFETY: opens (and closes again) a named mutex if it exists.
        unsafe {
            match OpenMutexW(SYNCHRONIZATION_SYNCHRONIZE, false, windows::core::w!("Local\\Sivryn.Desktop.Instance")) {
                Ok(handle) => {
                    let _ = CloseHandle(handle);
                    true
                }
                Err(_) => false,
            }
        }
    }

    pub fn os_version() -> String {
        use windows::Wdk::System::SystemServices::RtlGetVersion;
        use windows::Win32::System::SystemInformation::OSVERSIONINFOW;
        let mut info = OSVERSIONINFOW { dwOSVersionInfoSize: size_of::<OSVERSIONINFOW>() as u32, ..Default::default() };
        // SAFETY: a correctly sized struct; RtlGetVersion doesn't lie about the version like GetVersionEx.
        let _ = unsafe { RtlGetVersion(&mut info) };
        // Windows 11 still reports 10.0; the build tells them apart (22000+ is 11).
        format!("Windows {}.{} build {}", info.dwMajorVersion, info.dwMinorVersion, info.dwBuildNumber)
    }
}

pub static UNCLEAN: AtomicBool = AtomicBool::new(false);
pub fn start_session() {
    if let Some(dir) = crate::settings::config_dir() {
        let _ = std::fs::create_dir_all(&dir);
        let path = dir.join("session.running");
        UNCLEAN.store(path.exists(), Ordering::Relaxed);
        let _ = std::fs::write(path, b"1");
    }
}
pub fn clean_exit() {
    if let Some(dir) = crate::settings::config_dir() {
        let _ = std::fs::remove_file(dir.join("session.running"));
    }
}
