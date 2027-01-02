//! Fetching documents, and new versions of the program.
use std::ffi::c_void;
use windows::core::*;
use windows::Win32::Foundation::{ERROR_FILE_TOO_LARGE, E_INVALIDARG, E_OUTOFMEMORY};
use windows::Win32::Networking::WinHttp::*;

struct Handle(*mut c_void);
impl Handle {
    fn new(p: *mut c_void) -> Result<Handle> {
        if p.is_null() {
            Err(Error::from_thread())
        } else {
            Ok(Handle(p))
        }
    }
}
impl Drop for Handle {
    fn drop(&mut self) {
        unsafe {
            let _ = WinHttpCloseHandle(self.0);
        }
    }
}

const LIMIT: usize = 8 << 20;

pub fn get(url: &str) -> Result<String> {
    let bytes = fetch(url, LIMIT, |_| {})?;
    Ok(String::from_utf8(bytes).unwrap_or_else(|e| String::from_utf8_lossy(e.as_bytes()).into_owned()))
}
/// The server has answered that there is no such thing.
pub fn missing(e: &Error) -> bool {
    e.code() == status(404)
}
fn status(code: u32) -> HRESULT {
    HRESULT(0x8019_0000u32 as i32 | code as i32)
}

/// Collect a bounded document. Executable downloads use the streaming form.
pub fn fetch(url: &str, limit: usize, mut so_far: impl FnMut(usize)) -> Result<Vec<u8>> {
    let mut out = Vec::new();
    download(url, limit, |chunk| {
        out.try_reserve(chunk.len()).map_err(|_| Error::from_hresult(E_OUTOFMEMORY))?;
        out.extend_from_slice(chunk);
        so_far(out.len());
        Ok(())
    })?;
    Ok(out)
}

fn read_body(limit: usize, mut read: impl FnMut(&mut [u8]) -> Result<usize>, mut consume: impl FnMut(&[u8]) -> Result<()>) -> Result<()> {
    let mut buffer = [0u8; 16 * 1024];
    let mut remaining = limit;
    loop {
        // Even at the exact limit, distinguish EOF from a longer response.
        let requested = buffer.len().min(remaining.saturating_add(1));
        let n = read(&mut buffer[..requested])?;
        if n == 0 {
            return Ok(());
        }
        if n > remaining || n > requested {
            return Err(Error::from_hresult(ERROR_FILE_TOO_LARGE.to_hresult()));
        }
        consume(&buffer[..n])?;
        remaining -= n;
    }
}

fn target(url: &str) -> Result<(HSTRING, u16, HSTRING)> {
    if url.is_empty() || url.contains('\0') {
        return Err(E_INVALIDARG.into());
    }
    let wide: Vec<u16> = url.encode_utf16().collect();
    let mut u = URL_COMPONENTS { dwStructSize: size_of::<URL_COMPONENTS>() as u32, dwHostNameLength: u32::MAX, dwUrlPathLength: u32::MAX, ..Default::default() };
    unsafe { WinHttpCrackUrl(&wide, 0, &mut u)? };
    if u.nScheme != WINHTTP_INTERNET_SCHEME_HTTPS || u.dwHostNameLength == 0 {
        return Err(E_INVALIDARG.into());
    }
    // Components point into the caller's UTF-16 buffer. Slice that buffer
    // instead of dereferencing a missing path or an out-of-range pointer.
    let suffix = |ptr: PWSTR| {
        let bytes = ptr.0.addr().checked_sub(wide.as_ptr().addr())?;
        if !bytes.is_multiple_of(size_of::<u16>()) {
            return None;
        }
        wide.get(bytes / size_of::<u16>()..)
    };
    let host = suffix(u.lpszHostName).and_then(|s| s.get(..u.dwHostNameLength as usize)).ok_or_else(|| Error::from_hresult(E_INVALIDARG))?;
    let path = if u.dwUrlPathLength == 0 { HSTRING::from("/") } else { HSTRING::from_wide(suffix(u.lpszUrlPath).ok_or_else(|| Error::from_hresult(E_INVALIDARG))?) };
    Ok((HSTRING::from_wide(host), u.nPort, path))
}

pub fn download(url: &str, limit: usize, consume: impl FnMut(&[u8]) -> Result<()>) -> Result<()> {
    let (host, port, path) = target(url)?;
    unsafe {
        let agent = HSTRING::from(format!("{}/{}", smooth_core::APP, env!("CARGO_PKG_VERSION")));
        let s = Handle::new(WinHttpOpen(&agent, WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY, None, None, 0))?;
        WinHttpSetTimeouts(s.0, 5000, 5000, 5000, 10000)?;
        // No compression: with it, reading fails on some machines, and the documents are small.
        let c = Handle::new(WinHttpConnect(s.0, &host, port, 0))?;
        let r = Handle::new(WinHttpOpenRequest(c.0, w!("GET"), &path, None, None, std::ptr::null(), WINHTTP_FLAG_SECURE))?;
        WinHttpSendRequest(r.0, None, None, 0, 0, 0)?;
        WinHttpReceiveResponse(r.0, std::ptr::null_mut())?;
        let (mut code, mut n) = (0u32, 4u32);
        WinHttpQueryHeaders(r.0, WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER, None, Some(&mut code as *mut _ as _), &mut n, std::ptr::null_mut())?;
        if code != 200 {
            return Err(Error::new(status(code), format!("HTTP {code}")));
        }
        read_body(
            limit,
            |b| {
                let mut n = 0;
                WinHttpReadData(r.0, b.as_mut_ptr() as _, b.len() as u32, &mut n)?;
                Ok(n as usize)
            },
            consume,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Read;

    #[test]
    fn https_targets_keep_queries_and_handle_missing_paths() -> Result<()> {
        for bad in ["", "http://example.org/a", "https://example.org/\0bad", "file:///C:/test"] {
            assert!(target(bad).is_err());
        }
        let (host, port, path) = target("https://example.org:8443/path?q=abc&n=2")?;
        assert_eq!(host.to_string(), "example.org");
        assert_eq!(port, 8443);
        assert_eq!(path.to_string(), "/path?q=abc&n=2");
        assert_eq!(target("https://example.org")?.2.to_string(), "/");
        Ok(())
    }

    #[test]
    fn strict_limit_distinguishes_eof_and_an_extra_byte() {
        for limit in [0, 1, 16_383, 16_384, 16_385, 40_000] {
            for extra in [0, 1] {
                let bytes = vec![5; limit + extra];
                let mut input = bytes.as_slice();
                let mut written = 0;
                let result = read_body(
                    limit,
                    |buf| Ok(input.read(buf)?),
                    |chunk| {
                        written += chunk.len();
                        assert!(written <= limit);
                        Ok(())
                    },
                );
                if extra == 0 {
                    result.unwrap();
                    assert_eq!(written, limit);
                } else {
                    assert_eq!(result.unwrap_err().code(), ERROR_FILE_TOO_LARGE.to_hresult());
                }
            }
        }
    }

    #[test]
    fn an_output_error_stops_network_reads_immediately() {
        let mut reads = 0;
        let result = read_body(
            100,
            |_| {
                reads += 1;
                Ok(1)
            },
            |_| Err(E_OUTOFMEMORY.into()),
        );
        assert_eq!(reads, 1);
        assert_eq!(result.unwrap_err().code(), E_OUTOFMEMORY);
    }
}
