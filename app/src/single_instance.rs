use std::path::{Path, PathBuf};

/// Strip Windows verbatim path prefixes (`\\?\` and `\\?\UNC\`) so paths work
/// cleanly with `convertFileSrc`, PDF.js, and library ID hashing.
fn strip_verbatim_prefix(path: String) -> String {
    if let Some(rest) = path.strip_prefix(r"\\?\UNC\") {
        format!(r"\\{rest}")
    } else if let Some(rest) = path.strip_prefix(r"\\?\") {
        rest.to_string()
    } else {
        path
    }
}

fn percent_decode(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let Ok(hex) = std::str::from_utf8(&bytes[i + 1..i + 3]) {
                if let Ok(byte) = u8::from_str_radix(hex, 16) {
                    out.push(byte);
                    i += 3;
                    continue;
                }
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn normalize_arg_to_path(raw: &str) -> Option<PathBuf> {
    let trimmed = raw.trim().trim_matches('"');
    if trimmed.is_empty() || trimmed.starts_with('-') {
        return None;
    }
    let decoded = if let Some(rest) = trimmed.strip_prefix("file://") {
        let decoded = percent_decode(rest);
        // On Windows `file:///C:/path` leaves a leading slash before drive letter.
        #[cfg(target_os = "windows")]
        {
            let without_host = decoded.strip_prefix("localhost/").unwrap_or(&decoded);
            if without_host.starts_with('/')
                && without_host.len() >= 3
                && without_host.as_bytes()[2] == b':'
            {
                without_host[1..].to_string()
            } else {
                without_host.to_string()
            }
        }
        #[cfg(not(target_os = "windows"))]
        {
            decoded
        }
    } else {
        trimmed.to_string()
    };

    let candidate = Path::new(&decoded);
    let abs = if candidate.is_absolute() {
        candidate.to_path_buf()
    } else {
        std::env::current_dir().ok()?.join(candidate)
    };
    if !abs.is_file() {
        return None;
    }
    Some(abs)
}

/// Extract valid, existing, normalized file paths from CLI arguments (skipping argv[0] and flags).
pub fn extract_file_args(args: impl IntoIterator<Item = String>) -> Vec<String> {
    let mut out = Vec::new();
    for raw in args.into_iter().skip(1) {
        let Some(abs) = normalize_arg_to_path(&raw) else {
            continue;
        };
        let normalized = std::fs::canonicalize(&abs)
            .unwrap_or(abs)
            .to_string_lossy()
            .into_owned();
        let cleaned = strip_verbatim_prefix(normalized);
        if !out.iter().any(|existing: &String| existing.eq_ignore_ascii_case(&cleaned)) {
            out.push(cleaned);
        }
    }
    out
}

#[cfg(target_os = "windows")]
mod imp {
    use std::ffi::OsStr;
    use std::os::windows::ffi::OsStrExt;
    use std::ptr::{null, null_mut};
    use std::thread;
    use std::time::{Duration, Instant};
    use windows_sys::Win32::Foundation::{
        CloseHandle, GetLastError, ERROR_ALREADY_EXISTS, ERROR_BROKEN_PIPE, ERROR_PIPE_CONNECTED,
        GENERIC_WRITE, HANDLE, INVALID_HANDLE_VALUE,
    };
    use windows_sys::Win32::Storage::FileSystem::{
        CreateFileW, ReadFile, WriteFile, FILE_ATTRIBUTE_NORMAL, FILE_SHARE_NONE, OPEN_EXISTING,
        PIPE_ACCESS_INBOUND,
    };
    use windows_sys::Win32::System::Pipes::{
        ConnectNamedPipe, CreateNamedPipeW, DisconnectNamedPipe, WaitNamedPipeW,
        PIPE_READMODE_BYTE, PIPE_TYPE_BYTE, PIPE_WAIT,
    };
    use windows_sys::Win32::System::Threading::CreateMutexW;

    const MUTEX_NAME: &str = r"Local\com.scholarust.app.single_instance.v1";
    const PIPE_NAME: &str = r"\\.\pipe\com.scholarust.app.ipc.v1";
    const MAX_IPC_BYTES: usize = 64 * 1024;

    fn wide_null(value: &str) -> Vec<u16> {
        OsStr::new(value).encode_wide().chain(std::iter::once(0)).collect()
    }

    pub struct InstanceGuard(HANDLE);

    unsafe impl Send for InstanceGuard {}

    impl Drop for InstanceGuard {
        fn drop(&mut self) {
            if !self.0.is_null() && self.0 != INVALID_HANDLE_VALUE {
                unsafe {
                    CloseHandle(self.0);
                }
            }
        }
    }

    fn forward_to_primary(paths: &[String]) {
        let Ok(payload) = serde_json::to_vec(paths) else {
            return;
        };
        if payload.len() > MAX_IPC_BYTES {
            return;
        }
        let pipe_name = wide_null(PIPE_NAME);
        let deadline = Instant::now() + Duration::from_millis(1200);
        loop {
            let handle = unsafe {
                CreateFileW(
                    pipe_name.as_ptr(),
                    GENERIC_WRITE,
                    FILE_SHARE_NONE,
                    null(),
                    OPEN_EXISTING,
                    FILE_ATTRIBUTE_NORMAL,
                    null_mut(),
                )
            };
            if handle != INVALID_HANDLE_VALUE && !handle.is_null() {
                let mut written = 0u32;
                unsafe {
                    WriteFile(
                        handle,
                        payload.as_ptr(),
                        payload.len() as u32,
                        &mut written,
                        null_mut(),
                    );
                    CloseHandle(handle);
                }
                return;
            }
            if Instant::now() >= deadline {
                return;
            }
            unsafe {
                WaitNamedPipeW(pipe_name.as_ptr(), 120);
            }
            thread::sleep(Duration::from_millis(40));
        }
    }

    pub fn try_acquire_or_forward(file_args: &[String]) -> Option<InstanceGuard> {
        let mutex_name = wide_null(MUTEX_NAME);
        let handle = unsafe { CreateMutexW(null(), 0, mutex_name.as_ptr()) };
        if handle.is_null() {
            // Fail open rather than preventing the app from launching.
            return Some(InstanceGuard(null_mut()));
        }
        let already_exists = unsafe { GetLastError() } == ERROR_ALREADY_EXISTS;
        if already_exists {
            forward_to_primary(file_args);
            unsafe {
                CloseHandle(handle);
            }
            return None;
        }
        Some(InstanceGuard(handle))
    }

    pub fn start_ipc_listener<F>(on_paths: F)
    where
        F: Fn(Vec<String>) + Send + 'static,
    {
        thread::Builder::new()
            .name("scholarust-ipc".into())
            .spawn(move || {
                let pipe_name = wide_null(PIPE_NAME);
                let pipe = unsafe {
                    CreateNamedPipeW(
                        pipe_name.as_ptr(),
                        PIPE_ACCESS_INBOUND,
                        PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT,
                        4,
                        0,
                        MAX_IPC_BYTES as u32,
                        0,
                        null(),
                    )
                };
                if pipe == INVALID_HANDLE_VALUE || pipe.is_null() {
                    return;
                }
                loop {
                    let connected = unsafe { ConnectNamedPipe(pipe, null_mut()) } != 0
                        || unsafe { GetLastError() } == ERROR_PIPE_CONNECTED;
                    if !connected {
                        thread::sleep(Duration::from_millis(50));
                        continue;
                    }
                    let mut buf = Vec::new();
                    let mut chunk = [0u8; 4096];
                    loop {
                        let mut read = 0u32;
                        let ok = unsafe {
                            ReadFile(
                                pipe,
                                chunk.as_mut_ptr(),
                                chunk.len() as u32,
                                &mut read,
                                null_mut(),
                            )
                        };
                        if read > 0 {
                            let take = (MAX_IPC_BYTES.saturating_sub(buf.len())).min(read as usize);
                            buf.extend_from_slice(&chunk[..take]);
                        }
                        if ok == 0 {
                            let err = unsafe { GetLastError() };
                            if err == ERROR_BROKEN_PIPE {
                                break;
                            }
                            break;
                        }
                        if read == 0 || buf.len() >= MAX_IPC_BYTES {
                            break;
                        }
                    }
                    unsafe {
                        DisconnectNamedPipe(pipe);
                    }
                    if let Ok(paths) = serde_json::from_slice::<Vec<String>>(&buf) {
                        on_paths(paths);
                    }
                }
            })
            .ok();
    }
}

#[cfg(not(target_os = "windows"))]
mod imp {
    pub struct InstanceGuard;

    pub fn try_acquire_or_forward(_file_args: &[String]) -> Option<InstanceGuard> {
        Some(InstanceGuard)
    }

    pub fn start_ipc_listener<F>(_on_paths: F)
    where
        F: Fn(Vec<String>) + Send + 'static,
    {
    }
}

pub use imp::{start_ipc_listener, try_acquire_or_forward};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strip_verbatim_handles_drive_and_unc() {
        assert_eq!(
            strip_verbatim_prefix(r"\\?\C:\Users\demo\paper.pdf".into()),
            r"C:\Users\demo\paper.pdf"
        );
        assert_eq!(
            strip_verbatim_prefix(r"\\?\UNC\server\share\book.epub".into()),
            r"\\server\share\book.epub"
        );
        assert_eq!(
            strip_verbatim_prefix(r"C:\normal\file.txt".into()),
            r"C:\normal\file.txt"
        );
    }

    #[test]
    fn extract_file_args_skips_flags_missing_and_deduplicates() {
        let tmp = std::env::temp_dir().join(format!(
            "scholarust-arg-test-{}.txt",
            std::process::id()
        ));
        std::fs::write(&tmp, "hello").unwrap();
        let raw_path = tmp.to_string_lossy().into_owned();
        let missing = tmp
            .with_file_name("scholarust-definitely-missing-file.pdf")
            .to_string_lossy()
            .into_owned();

        let extracted = extract_file_args(vec![
            "scholarust.exe".into(),
            "--some-flag".into(),
            "-q".into(),
            "".into(),
            missing,
            raw_path.clone(),
            raw_path,
        ]);
        let _ = std::fs::remove_file(&tmp);

        assert_eq!(extracted.len(), 1);
        assert!(!extracted[0].starts_with(r"\\?\"));
        assert!(extracted[0].ends_with(".txt"));
    }

    #[test]
    fn percent_decode_handles_spaces() {
        assert_eq!(percent_decode("my%20paper%201.pdf"), "my paper 1.pdf");
        assert_eq!(percent_decode("plain%ZZ.pdf"), "plain%ZZ.pdf");
    }
}
