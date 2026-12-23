//! Finding and running the bundled ffmpeg.
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::OnceLock;

pub fn ffmpeg_path() -> &'static PathBuf {
    static P: OnceLock<PathBuf> = OnceLock::new();
    P.get_or_init(|| {
        if let Some(p) = std::env::var_os("WATCHTOWER_FFMPEG") {
            return p.into();
        }
        let name = if cfg!(windows) { "ffmpeg.exe" } else { "ffmpeg" };
        std::env::current_exe()
            .ok()
            .and_then(|e| e.parent().map(|d| d.join(name)))
            .filter(|p| p.is_file())
            .unwrap_or_else(|| name.into())
    })
}

pub fn ffmpeg() -> Command {
    let mut c = Command::new(ffmpeg_path());
    c.args(["-hide_banner", "-nostats", "-loglevel", "warning"]);
    c.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        c.creation_flags(0x0800_0000); // no console window
    }
    c
}

/// Starts ffmpeg so that it can never outlive WatchTower, even after a crash.
pub fn spawn(cmd: &mut Command) -> std::io::Result<Child> {
    let child = cmd.spawn()?;
    #[cfg(windows)]
    {
        use std::os::windows::io::AsRawHandle;
        use windows_sys::Win32::System::JobObjects::*;
        static JOB: OnceLock<usize> = OnceLock::new();
        // SAFETY: plain Win32 calls with a zeroed, correctly sized struct; the job handle lives as long as the app.
        unsafe {
            let job = *JOB.get_or_init(|| {
                let job = CreateJobObjectW(std::ptr::null(), std::ptr::null());
                let mut info: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = std::mem::zeroed();
                info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
                let size = std::mem::size_of_val(&info) as u32;
                SetInformationJobObject(job, JobObjectExtendedLimitInformation, &info as *const _ as _, size);
                job as usize
            });
            AssignProcessToJobObject(job as _, child.as_raw_handle() as _);
        }
    }
    Ok(child)
}

pub fn open_folder(p: &std::path::Path) {
    let _ = std::fs::create_dir_all(p);
    let prog = if cfg!(windows) { "explorer" } else { "open" };
    let _ = Command::new(prog).arg(p).spawn();
}

pub fn free_bytes(path: &std::path::Path) -> Option<u64> {
    let mut p = path;
    while !p.exists() {
        p = p.parent()?;
    }
    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStrExt;
        let w: Vec<u16> = p.as_os_str().encode_wide().chain([0]).collect();
        let mut free = 0u64;
        // SAFETY: `w` is NUL-terminated and `free` is a valid out pointer.
        let ok = unsafe {
            windows_sys::Win32::Storage::FileSystem::GetDiskFreeSpaceExW(w.as_ptr(), &mut free, std::ptr::null_mut(), std::ptr::null_mut())
        };
        (ok != 0).then_some(free)
    }
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStrExt;
        let c = std::ffi::CString::new(p.as_os_str().as_bytes()).ok()?;
        // SAFETY: valid C string and zeroed out struct.
        unsafe {
            let mut s: libc::statvfs = std::mem::zeroed();
            (libc::statvfs(c.as_ptr(), &mut s) == 0).then(|| s.f_bavail as u64 * s.f_frsize as u64)
        }
    }
}

/// While true, Windows will not go to sleep (the screen may still turn off).
pub fn keep_awake(on: bool) {
    #[cfg(windows)]
    // SAFETY: simple flag call.
    unsafe {
        use windows_sys::Win32::System::Power::*;
        SetThreadExecutionState(if on { ES_CONTINUOUS | ES_SYSTEM_REQUIRED } else { ES_CONTINUOUS });
    }
    #[cfg(not(windows))]
    let _ = on;
}

#[cfg(windows)]
const RUN_KEY: &str = r"HKCU\Software\Microsoft\Windows\CurrentVersion\Run";

#[cfg(windows)]
fn reg(args: &[&str]) -> bool {
    use std::os::windows::process::CommandExt;
    Command::new("reg").args(args).creation_flags(0x0800_0000).stdout(Stdio::null()).stderr(Stdio::null()).status().is_ok_and(|s| s.success())
}

pub fn autostart_enabled() -> bool {
    #[cfg(windows)]
    return reg(&["query", RUN_KEY, "/v", "WatchTower"]);
    #[cfg(not(windows))]
    false
}

pub fn set_autostart(on: bool) {
    #[cfg(windows)]
    {
        let exe = format!("\"{}\"", std::env::current_exe().unwrap_or_default().display());
        if on {
            reg(&["add", RUN_KEY, "/v", "WatchTower", "/t", "REG_SZ", "/d", &exe, "/f"]);
        } else {
            reg(&["delete", RUN_KEY, "/v", "WatchTower", "/f"]);
        }
    }
    #[cfg(not(windows))]
    let _ = on;
}
