//! Blocking WinHTTP transfers for the setup worker. The installer verifies the
//! complete SHA-256 before promoting a partial file or opening an archive.
use crate::wide;
use std::{
    ffi::c_void,
    fs::{File, OpenOptions},
    io::{self, Seek, SeekFrom, Write},
    os::windows::fs::OpenOptionsExt,
    path::Path,
    ptr::{null, null_mut},
    sync::atomic::{AtomicBool, Ordering},
    thread,
    time::{Duration, Instant},
};
use windows_sys::{
    core::w,
    Win32::{Foundation::GetLastError, Networking::WinHttp::*},
};

#[derive(Debug)]
enum Failure {
    Retry(String),
    Stop(String),
}

impl From<io::Error> for Failure {
    fn from(error: io::Error) -> Self {
        Self::Stop(error.to_string())
    }
}

fn network_error(code: u32) -> Failure {
    // Do not include the redirect URL, which can contain a temporary signature.
    let detail = format!("WinHTTP {code}");
    match code {
        ERROR_WINHTTP_TIMEOUT
        | ERROR_WINHTTP_CANNOT_CONNECT
        | ERROR_WINHTTP_CONNECTION_ERROR
        | ERROR_WINHTTP_NAME_NOT_RESOLVED
        | ERROR_WINHTTP_RESEND_REQUEST => Failure::Retry(detail),
        _ => Failure::Stop(detail),
    }
}

fn check(ok: i32) -> Result<(), Failure> {
    if ok == 0 {
        return Err(network_error(unsafe { GetLastError() }));
    }
    Ok(())
}

struct Handle(*mut c_void);
impl Handle {
    fn new(raw: *mut c_void) -> Result<Self, Failure> {
        check((!raw.is_null()) as i32)?;
        Ok(Self(raw))
    }

    fn option(&self, key: u32, value: u32) -> Result<(), Failure> {
        unsafe {
            check(WinHttpSetOption(
                self.0,
                key,
                (&value as *const u32).cast(),
                4,
            ))
        }
    }

    fn header(&self, key: u32) -> Result<Option<String>, Failure> {
        // Only numeric status, length and Content-Range are requested.
        let mut buf = [0u16; 128];
        let mut len = size_of_val(&buf) as u32;
        unsafe {
            if WinHttpQueryHeaders(
                self.0,
                key,
                null(),
                buf.as_mut_ptr().cast(),
                &mut len,
                null_mut(),
            ) == 0
            {
                let code = GetLastError();
                if code == ERROR_WINHTTP_HEADER_NOT_FOUND {
                    return Ok(None);
                }
                return Err(network_error(code));
            }
        }
        Ok(Some(String::from_utf16_lossy(&buf[..len as usize / 2])))
    }
}

impl Drop for Handle {
    fn drop(&mut self) {
        unsafe {
            WinHttpCloseHandle(self.0);
        }
    }
}

fn check_cancel(cancel: &AtomicBool) -> Result<(), Failure> {
    if cancel.load(Ordering::Relaxed) {
        return Err(Failure::Stop("Canceled".into()));
    }
    Ok(())
}

// An open-ended byte range must describe the exact remaining suffix. A server
// ignoring Range may send a full 200 instead; never append that to a prefix.
fn response_offset(
    status: u16,
    requested: u64,
    size: u64,
    range: Option<&str>,
    length: Option<&str>,
) -> Result<u64, Failure> {
    let matches_suffix =
        |s: &str| s.eq_ignore_ascii_case(&format!("bytes {requested}-{}/{size}", size - 1));
    let start = match status {
        200 if range.is_none() => 0,
        206 if range.is_some_and(matches_suffix) => requested,
        200 | 206 => {
            return Err(Failure::Stop(format!(
                "HTTP {status}: invalid Content-Range"
            )))
        }
        408 | 429 | 500..=599 => return Err(Failure::Retry(format!("HTTP {status}"))),
        _ => return Err(Failure::Stop(format!("HTTP {status}"))),
    };
    if length.is_some_and(|len| len.parse::<u64>().ok() != Some(size - start)) {
        return Err(Failure::Stop(format!(
            "HTTP {status}: unexpected Content-Length"
        )));
    }
    Ok(start)
}

fn transfer(
    url: &str,
    file: &mut File,
    size: u64,
    cancel: &AtomicBool,
    progress: &mut dyn FnMut(u64),
) -> Result<(), Failure> {
    check_cancel(cancel)?;
    let local = file.metadata()?.len();
    if local == size {
        progress(size);
        return Ok(());
    }
    let offset = if local < size { local } else { 0 };
    progress(offset);
    // Initial URLs are fixed HTTPS asset URLs. WinHTTP resolves and follows
    // their signed CDN redirects, including relative redirects.
    let (host, path) = url
        .strip_prefix("https://")
        .and_then(|s| s.split_once('/'))
        .filter(|(h, _)| {
            !h.is_empty()
                && h.bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-'))
        })
        .ok_or_else(|| Failure::Stop("Invalid HTTPS source".into()))?;
    let mut headers = "Accept-Encoding: identity\r\n".to_owned();
    if offset != 0 {
        headers.push_str(&format!("Range: bytes={offset}-\r\n"));
    }
    let headers = wide(&headers);
    // Declare parent handles first so they outlive the synchronous request.
    let session;
    let connection;
    let request;
    unsafe {
        session = Handle::new(WinHttpOpen(
            w!("DiscordZhTW/Setup"),
            WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY,
            null(),
            null(),
            0,
        ))?;
        check(WinHttpSetTimeouts(session.0, 5000, 8000, 12000, 15000))?;
        connection = Handle::new(WinHttpConnect(
            session.0,
            wide(host).as_ptr(),
            INTERNET_DEFAULT_HTTPS_PORT,
            0,
        ))?;
        request = Handle::new(WinHttpOpenRequest(
            connection.0,
            w!("GET"),
            wide(&format!("/{path}")).as_ptr(),
            null(),
            null(),
            null(),
            WINHTTP_FLAG_SECURE,
        ))?;
        request.option(
            WINHTTP_OPTION_REDIRECT_POLICY,
            WINHTTP_OPTION_REDIRECT_POLICY_DISALLOW_HTTPS_TO_HTTP,
        )?;
        request.option(
            WINHTTP_OPTION_AUTOLOGON_POLICY,
            WINHTTP_AUTOLOGON_SECURITY_LEVEL_HIGH,
        )?;
        check_cancel(cancel)?;
        check(WinHttpSendRequest(
            request.0,
            headers.as_ptr(),
            (headers.len() - 1) as u32,
            null(),
            0,
            0,
            0,
        ))?;
        check_cancel(cancel)?;
        check(WinHttpReceiveResponse(request.0, null_mut()))?;
    }
    let status = request
        .header(WINHTTP_QUERY_STATUS_CODE)?
        .and_then(|s| s.parse().ok())
        .ok_or_else(|| Failure::Stop("Missing HTTP status".into()))?;
    let mut done = response_offset(
        status,
        offset,
        size,
        request.header(WINHTTP_QUERY_CONTENT_RANGE)?.as_deref(),
        request.header(WINHTTP_QUERY_CONTENT_LENGTH)?.as_deref(),
    )?;
    check_cancel(cancel)?;
    if done != local {
        file.set_len(done)?;
        progress(done);
    }
    file.seek(SeekFrom::Start(done))?;
    let mut buf = vec![0u8; 128 * 1024];
    let mut last = Instant::now();
    while done < size {
        check_cancel(cancel)?;
        let mut read = 0;
        unsafe {
            check(WinHttpReadData(
                request.0,
                buf.as_mut_ptr().cast(),
                buf.len() as u32,
                &mut read,
            ))?;
        }
        if read == 0 {
            return Err(Failure::Retry(format!(
                "HTTP {status}: incomplete download"
            )));
        }
        if u64::from(read) > size - done {
            return Err(Failure::Stop(format!(
                "HTTP {status}: unexpected data size"
            )));
        }
        file.write_all(&buf[..read as usize])?;
        done += u64::from(read);
        if last.elapsed() >= Duration::from_millis(80) || done == size {
            progress(done);
            last = Instant::now();
        }
    }
    check_cancel(cancel)?;
    file.flush()?;
    Ok(())
}

pub(super) fn fetch(
    url: &str,
    partial: &Path,
    size: u64,
    cancel: &AtomicBool,
    progress: &mut dyn FnMut(u64),
) -> Result<(), String> {
    if size == 0 {
        return Err("Missing expected download size".into());
    }
    if cancel.load(Ordering::Relaxed) {
        return Err("Canceled".into());
    }
    let mut file = OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(false)
        .share_mode(0)
        .open(partial)
        .map_err(|err| err.to_string())?;
    let mut retry_delays = [1, 2, 4].into_iter();
    loop {
        match transfer(url, &mut file, size, cancel, progress) {
            Ok(()) => return Ok(()),
            Err(Failure::Stop(error)) => return Err(error),
            Err(Failure::Retry(error)) => {
                let Some(seconds) = retry_delays.next() else {
                    return Err(error);
                };
                for _ in 0..seconds * 10 {
                    if cancel.load(Ordering::Relaxed) {
                        return Err("Canceled".into());
                    }
                    thread::sleep(Duration::from_millis(100));
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resume_requires_exact_suffix_or_full_restart() {
        assert_eq!(
            response_offset(206, 3, 10, Some("bytes 3-9/10"), Some("7")).unwrap(),
            3
        );
        assert_eq!(response_offset(200, 3, 10, None, Some("10")).unwrap(), 0);
        assert_eq!(response_offset(200, 3, 10, None, None).unwrap(), 0);
        for range in [
            None,
            Some("bytes 0-9/10"),
            Some("bytes 3-8/10"),
            Some("bytes 3-9/11"),
        ] {
            assert!(response_offset(206, 3, 10, range, None).is_err());
        }
        assert!(response_offset(206, 3, 10, Some("bytes 3-9/10"), Some("8")).is_err());
        assert!(response_offset(200, 3, 10, None, Some("7")).is_err());
    }

    #[test]
    fn only_retry_transient_failures() {
        assert!(matches!(
            response_offset(503, 0, 10, None, None),
            Err(Failure::Retry(_))
        ));
        assert!(matches!(
            response_offset(404, 0, 10, None, None),
            Err(Failure::Stop(_))
        ));
    }

    #[test]
    fn completed_partial_needs_no_request_and_cancellation_preserves_it() {
        let path =
            std::env::temp_dir().join(format!("DiscordZhTW-fetch-{}.partial", std::process::id()));
        File::create_new(&path)
            .unwrap()
            .write_all(b"ready")
            .unwrap();
        let cancel = AtomicBool::new(false);
        let mut observed = Vec::new();
        fetch("", &path, 5, &cancel, &mut |n| observed.push(n)).unwrap();
        assert_eq!(observed, [5]);
        cancel.store(true, Ordering::Relaxed);
        assert!(fetch("", &path, 6, &cancel, &mut |_| panic!()).is_err());
        assert_eq!(std::fs::read(&path).unwrap(), b"ready");
        std::fs::remove_file(path).unwrap();
    }
}
