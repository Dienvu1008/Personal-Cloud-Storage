//! Spike S-03 (Windows): load tdjson.dll dynamically and exercise the JSON interface WITHOUT any network use.
//! Throwaway spike code, not production. No third-party crates. No setTdlibParameters, no login, no api_id.
//!
//! Usage: spike-s03-tdjson-load <path-to-tdjson.dll> <expected-version> <expected-commit-hash>

use std::ffi::{c_char, c_int, c_void, CStr, CString};
use std::os::windows::ffi::OsStrExt;

#[link(name = "kernel32")]
extern "system" {
    fn LoadLibraryExW(name: *const u16, file: *mut c_void, flags: u32) -> *mut c_void;
    fn GetProcAddress(module: *mut c_void, name: *const c_char) -> *mut c_void;
    fn GetLastError() -> u32;
}

const LOAD_WITH_ALTERED_SEARCH_PATH: u32 = 0x0000_0008;

type TdExecute = unsafe extern "C" fn(*const c_char) -> *const c_char;
type TdCreateClientId = unsafe extern "C" fn() -> c_int;
type TdSend = unsafe extern "C" fn(c_int, *const c_char);
type TdReceive = unsafe extern "C" fn(f64) -> *const c_char;

unsafe fn sym<T>(m: *mut c_void, name: &str) -> T {
    let c = CString::new(name).unwrap();
    let p = GetProcAddress(m, c.as_ptr());
    assert!(!p.is_null(), "missing export {name}");
    std::mem::transmute_copy::<*mut c_void, T>(&p)
}

fn out(p: *const c_char) -> Option<String> {
    if p.is_null() { None } else { Some(unsafe { CStr::from_ptr(p) }.to_string_lossy().into_owned()) }
}

fn json_str(s: &str, key: &str) -> Option<String> {
    let pat = format!("\"{key}\":\"");
    let i = s.find(&pat)? + pat.len();
    let j = s[i..].find('"')? + i;
    Some(s[i..j].to_string())
}

fn main() {
    let a: Vec<String> = std::env::args().collect();
    if a.len() != 4 { eprintln!("usage: {} <tdjson.dll> <expected-version> <expected-commit>", a[0]); std::process::exit(2); }
    let wide: Vec<u16> = std::ffi::OsStr::new(&a[1]).encode_wide().chain(Some(0)).collect();
    let (execute, create, send, receive);
    unsafe {
        let m = LoadLibraryExW(wide.as_ptr(), std::ptr::null_mut(), LOAD_WITH_ALTERED_SEARCH_PATH);
        if m.is_null() { eprintln!("LoadLibrary failed, error {}", GetLastError()); std::process::exit(1); }
        execute = sym::<TdExecute>(m, "td_execute");
        create = sym::<TdCreateClientId>(m, "td_create_client_id");
        send = sym::<TdSend>(m, "td_send");
        receive = sym::<TdReceive>(m, "td_receive");
    }
    println!("loaded {}", a[1]);
    let exec = |req: &str| -> String { let c = CString::new(req).unwrap(); out(unsafe { execute(c.as_ptr()) }).unwrap_or_default() };

    // Keep TDLib quiet and make sure nothing is logged to the console.
    println!("setLogVerbosityLevel -> {}", exec(r#"{"@type":"setLogVerbosityLevel","new_verbosity_level":1}"#));

    // Synchronous, offline queries documented for options "version" and "commit_hash".
    let v = exec(r#"{"@type":"getOption","name":"version"}"#);
    let h = exec(r#"{"@type":"getOption","name":"commit_hash"}"#);
    let version = json_str(&v, "value").unwrap_or_default();
    let commit = json_str(&h, "value").unwrap_or_default();
    println!("version     = {version}");
    println!("commit_hash = {commit}");
    assert_eq!(version, a[2], "version mismatch");
    assert_eq!(commit, a[3], "commit hash mismatch");
    println!("PASS version and commit_hash match the pin");

    // JSON client loop, offline only: create a client and ask for the authorization state.
    // No setTdlibParameters is ever sent, so TDLib has no api_id and makes no network connection.
    let id = unsafe { create() };
    println!("client id = {id}");
    let req = CString::new(r#"{"@type":"getAuthorizationState","@extra":"probe-1"}"#).unwrap();
    unsafe { send(id, req.as_ptr()) };
    let mut got_state = false;
    let t0 = std::time::Instant::now();
    while t0.elapsed().as_secs() < 15 && !got_state {
        if let Some(s) = out(unsafe { receive(1.0) }) {
            let ty = json_str(&s, "@type").unwrap_or_default();
            let extra = json_str(&s, "@extra").unwrap_or_default();
            println!("received @type={ty} @extra={extra}");
            if extra == "probe-1" && ty == "authorizationStateWaitTdlibParameters" { got_state = true; }
        }
    }
    assert!(got_state, "did not receive authorizationStateWaitTdlibParameters");
    println!("PASS client loop works, state = authorizationStateWaitTdlibParameters (no parameters sent, no network)");

    // Hold the process open briefly so an external check can list its network connections.
    if let Ok(secs) = std::env::var("PCS_SPIKE_HOLD_SECS") {
        let n: u64 = secs.parse().unwrap_or(0);
        println!("holding {n}s for connection sampling");
        std::thread::sleep(std::time::Duration::from_secs(n));
    }

    // Clean shutdown.
    let close = CString::new(r#"{"@type":"close","@extra":"probe-close"}"#).unwrap();
    unsafe { send(id, close.as_ptr()) };
    let t1 = std::time::Instant::now();
    let mut closed = false;
    while t1.elapsed().as_secs() < 15 && !closed {
        if let Some(s) = out(unsafe { receive(1.0) }) {
            // The closed state arrives nested inside an updateAuthorizationState object.
            if s.contains("\"authorizationStateClosed\"") { closed = true; }
        }
    }
    println!("closed cleanly: {closed}");
    assert!(closed);
    println!("ALL CHECKS PASSED");
}
