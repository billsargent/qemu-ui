//! Win32 implementation. Every `unsafe` block calls one documented API with
//! arguments built right here; see the SAFETY notes.

use std::io;
use std::mem::{size_of, zeroed};
use std::ptr::{null, null_mut};

use windows_sys::Win32::Foundation::{CloseHandle, HANDLE, WAIT_OBJECT_0};
use windows_sys::Win32::Security::{
    CreateRestrictedToken, CreateWellKnownSid, DISABLE_MAX_PRIVILEGE, SECURITY_MAX_SID_SIZE,
    SID_AND_ATTRIBUTES, TOKEN_ASSIGN_PRIMARY, TOKEN_DUPLICATE, TOKEN_QUERY,
    WinBuiltinAdministratorsSid,
};
use windows_sys::Win32::System::JobObjects::{
    AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_CPU_RATE_CONTROL_ENABLE,
    JOB_OBJECT_CPU_RATE_CONTROL_HARD_CAP, JOB_OBJECT_LIMIT_JOB_MEMORY,
    JOBOBJECT_CPU_RATE_CONTROL_INFORMATION, JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
    JobObjectCpuRateControlInformation, JobObjectExtendedLimitInformation,
    QueryInformationJobObject, SetInformationJobObject,
};
use windows_sys::Win32::System::Threading::{
    CREATE_NO_WINDOW, CreateProcessAsUserW, GetCurrentProcess, GetExitCodeProcess, INFINITE,
    OpenProcess, OpenProcessToken, PROCESS_INFORMATION, PROCESS_SET_QUOTA, PROCESS_TERMINATE,
    STARTUPINFOW, WaitForSingleObject,
};

use windows_sys::Win32::System::ProcessStatus::{
    GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS, PROCESS_MEMORY_COUNTERS_EX,
};
use windows_sys::Win32::System::Threading::PROCESS_QUERY_LIMITED_INFORMATION;

use windows_sys::Win32::Foundation::{
    DUPLICATE_SAME_ACCESS, DuplicateHandle, GENERIC_ALL, LocalFree,
};
use windows_sys::Win32::Security::Authorization::{
    EXPLICIT_ACCESS_W, GRANT_ACCESS, GetSecurityInfo, NO_MULTIPLE_TRUSTEE, SE_WINDOW_OBJECT,
    SetEntriesInAclW, SetSecurityInfo, TRUSTEE_IS_SID, TRUSTEE_IS_USER, TRUSTEE_W,
};
use windows_sys::Win32::Security::{
    ACL, DACL_SECURITY_INFORMATION, GetLengthSid, GetTokenInformation, NO_INHERITANCE,
    PSECURITY_DESCRIPTOR, TOKEN_USER, TokenUser,
};
use windows_sys::Win32::System::StationsAndDesktops::{GetProcessWindowStation, GetThreadDesktop};
use windows_sys::Win32::System::Threading::{
    CREATE_BREAKAWAY_FROM_JOB, CREATE_NEW_PROCESS_GROUP, DETACHED_PROCESS,
    DeleteProcThreadAttributeList, EXTENDED_STARTUPINFO_PRESENT, GetCurrentThreadId,
    InitializeProcThreadAttributeList, LPPROC_THREAD_ATTRIBUTE_LIST,
    PROC_THREAD_ATTRIBUTE_HANDLE_LIST, STARTF_USESTDHANDLES, STARTUPINFOEXW,
    UpdateProcThreadAttribute,
};

use crate::JobLimits;

/// An owned Win32 handle, closed on drop.
struct Handle(HANDLE);

impl Handle {
    fn check(h: HANDLE) -> io::Result<Handle> {
        if h.is_null() {
            Err(io::Error::last_os_error())
        } else {
            Ok(Handle(h))
        }
    }
}

impl Drop for Handle {
    fn drop(&mut self) {
        // SAFETY: we own this handle (it came from a successful Create/Open
        // call) and nothing else closes it.
        unsafe { CloseHandle(self.0) };
    }
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

fn ok(r: i32) -> io::Result<()> {
    if r == 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(())
    }
}

/// Create an anonymous job. Unnamed on purpose: a predictable name would let
/// another local process pre-create it and keep control of its limits. The
/// daemon holds the handle for as long as it needs the job.
fn create_job() -> io::Result<Handle> {
    // SAFETY: null security attributes mean the default descriptor; a null
    // name creates an unnamed job, so no existing object can be opened.
    Handle::check(unsafe { CreateJobObjectW(null(), null()) })
}

fn apply_limits(job: &Handle, limits: JobLimits) -> io::Result<()> {
    // SAFETY: an all-zero JOBOBJECT_EXTENDED_LIMIT_INFORMATION is valid (no
    // limits); we then set only the memory fields.
    let mut ext: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = unsafe { zeroed() };
    if let Some(m) = limits.memory_bytes {
        ext.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_JOB_MEMORY;
        ext.JobMemoryLimit = m as usize;
    }
    // Never KILL_ON_JOB_CLOSE: the VM must survive the daemon.
    // SAFETY: `ext` is a properly sized, initialised struct of the type the
    // information class expects, and the job handle is open with
    // JOB_OBJECT_SET_ATTRIBUTES (or full access from CreateJobObjectW).
    ok(unsafe {
        SetInformationJobObject(
            job.0,
            JobObjectExtendedLimitInformation,
            (&raw const ext).cast(),
            size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
        )
    })?;

    // SAFETY: all-zero means "CPU rate control off".
    let mut cpu: JOBOBJECT_CPU_RATE_CONTROL_INFORMATION = unsafe { zeroed() };
    if let Some(rate) = limits.cpu_rate {
        cpu.ControlFlags =
            JOB_OBJECT_CPU_RATE_CONTROL_ENABLE | JOB_OBJECT_CPU_RATE_CONTROL_HARD_CAP;
        cpu.Anonymous.CpuRate = rate.clamp(1, 10_000);
    }
    // SAFETY: as above, for the CPU rate information class.
    ok(unsafe {
        SetInformationJobObject(
            job.0,
            JobObjectCpuRateControlInformation,
            (&raw const cpu).cast(),
            size_of::<JOBOBJECT_CPU_RATE_CONTROL_INFORMATION>() as u32,
        )
    })
}

/// A job object holding one VM's QEMU. Dropping it closes the daemon's
/// handle; the job (never kill-on-close) lives on while QEMU runs.
pub struct Job(Handle);

// SAFETY: a job handle is a kernel object reference with no thread affinity;
// Win32 job APIs may be called on it from any thread.
unsafe impl Send for Job {}
// SAFETY: as above; the APIs we call on a shared reference are thread-safe.
unsafe impl Sync for Job {}

impl Job {
    /// Create a job with `limits` and put process `pid` in it. A process
    /// can be in several (nested) jobs; the strictest limit wins.
    pub fn assign(pid: u32, limits: JobLimits) -> io::Result<Job> {
        let job = create_job()?;
        apply_limits(&job, limits)?;
        // SAFETY: plain call with constant access rights and a pid.
        let proc =
            Handle::check(unsafe { OpenProcess(PROCESS_SET_QUOTA | PROCESS_TERMINATE, 0, pid) })?;
        // SAFETY: both handles are open and owned by us.
        ok(unsafe { AssignProcessToJobObject(job.0, proc.0) })?;
        Ok(Job(job))
    }

    /// Change the limits while the VM runs.
    pub fn set_limits(&self, limits: JobLimits) -> io::Result<()> {
        apply_limits(&self.0, limits)
    }

    /// Read the limits back (tests and diagnostics).
    pub fn limits(&self) -> io::Result<JobLimits> {
        query(&self.0)
    }
}

/// The commit charge (private bytes) of process `pid`: what a job memory
/// limit is measured against.
pub fn process_commit_bytes(pid: u32) -> io::Result<u64> {
    // SAFETY: plain call with constant access rights and a pid.
    let proc = Handle::check(unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) })?;
    // SAFETY: an all-zero counters struct is valid; the API fills it.
    let mut c: PROCESS_MEMORY_COUNTERS_EX = unsafe { zeroed() };
    c.cb = size_of::<PROCESS_MEMORY_COUNTERS_EX>() as u32;
    // SAFETY: the handle is open with QUERY_LIMITED_INFORMATION; `c` is a
    // PROCESS_MEMORY_COUNTERS_EX whose `cb` says so, which the API accepts
    // through a PROCESS_MEMORY_COUNTERS pointer.
    ok(unsafe {
        GetProcessMemoryInfo(proc.0, (&raw mut c).cast::<PROCESS_MEMORY_COUNTERS>(), c.cb)
    })?;
    Ok(c.PrivateUsage as u64)
}

fn query(job: &Handle) -> io::Result<JobLimits> {
    // SAFETY: zeroed out-structs, filled by the API; sizes match the types.
    let mut ext: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = unsafe { zeroed() };
    // SAFETY: as above.
    let mut cpu: JOBOBJECT_CPU_RATE_CONTROL_INFORMATION = unsafe { zeroed() };
    // SAFETY: valid out pointers of the right size; a null return length is allowed.
    ok(unsafe {
        QueryInformationJobObject(
            job.0,
            JobObjectExtendedLimitInformation,
            (&raw mut ext).cast(),
            size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
            null_mut(),
        )
    })?;
    // SAFETY: as above.
    ok(unsafe {
        QueryInformationJobObject(
            job.0,
            JobObjectCpuRateControlInformation,
            (&raw mut cpu).cast(),
            size_of::<JOBOBJECT_CPU_RATE_CONTROL_INFORMATION>() as u32,
            null_mut(),
        )
    })?;
    Ok(JobLimits {
        memory_bytes: (ext.BasicLimitInformation.LimitFlags & JOB_OBJECT_LIMIT_JOB_MEMORY != 0)
            .then_some(ext.JobMemoryLimit as u64),
        cpu_rate: if cpu.ControlFlags & JOB_OBJECT_CPU_RATE_CONTROL_ENABLE != 0 {
            // SAFETY: CpuRate is the active union member when ENABLE is set
            // without WEIGHT_BASED/MIN_MAX_RATE (the only way we set it).
            Some(unsafe { cpu.Anonymous.CpuRate })
        } else {
            None
        },
    })
}

/// A restricted copy of this process's token: every privilege but
/// SeChangeNotify removed, and the Administrators group deny-only.
fn restricted_token() -> io::Result<Handle> {
    let mut own: HANDLE = null_mut();
    // SAFETY: GetCurrentProcess is a pseudo-handle; `own` receives a new
    // handle we wrap and close.
    ok(unsafe {
        OpenProcessToken(
            GetCurrentProcess(),
            TOKEN_DUPLICATE | TOKEN_ASSIGN_PRIMARY | TOKEN_QUERY,
            &mut own,
        )
    })?;
    let own = Handle(own);

    let mut sid = [0u8; SECURITY_MAX_SID_SIZE as usize];
    let mut sid_len = sid.len() as u32;
    // SAFETY: `sid` is a buffer of SECURITY_MAX_SID_SIZE bytes, which the
    // API documents as always large enough; `sid_len` holds its size.
    ok(unsafe {
        CreateWellKnownSid(
            WinBuiltinAdministratorsSid,
            null_mut(),
            sid.as_mut_ptr().cast(),
            &mut sid_len,
        )
    })?;
    let deny = SID_AND_ATTRIBUTES {
        Sid: sid.as_mut_ptr().cast(),
        Attributes: 0,
    };
    let mut restricted: HANDLE = null_mut();
    // SAFETY: `own` is open with TOKEN_DUPLICATE; `deny` points into `sid`,
    // which lives until after the call; no restricting SIDs or privileges
    // arrays are passed (counts 0, null pointers).
    ok(unsafe {
        CreateRestrictedToken(
            own.0,
            DISABLE_MAX_PRIVILEGE,
            1,
            &deny,
            0,
            null(),
            0,
            null(),
            &mut restricted,
        )
    })?;
    Ok(Handle(restricted))
}

/// Run `command_line` with a restricted token (no admin rights, no
/// privileges), wait for it, and return its exit code. Used to check that
/// restricted spawning works on this host; QEMU is started with
/// [`spawn_restricted`].
pub fn run_restricted(command_line: &str) -> io::Result<u32> {
    grant_desktop_access()?;
    let token = restricted_token()?;
    let mut cmd = wide(command_line);
    // SAFETY: zeroed STARTUPINFOW with its size set is the documented
    // minimal initialisation.
    let mut si: STARTUPINFOW = unsafe { zeroed() };
    si.cb = size_of::<STARTUPINFOW>() as u32;
    // SAFETY: out-struct filled by the API.
    let mut pi: PROCESS_INFORMATION = unsafe { zeroed() };
    // SAFETY: the token is a restricted copy of our own primary token (so no
    // SeAssignPrimaryToken privilege is needed); `cmd` is a writable
    // NUL-terminated buffer as the API requires; no handles are inherited.
    ok(unsafe {
        CreateProcessAsUserW(
            token.0,
            null(),
            cmd.as_mut_ptr(),
            null(),
            null(),
            0,
            CREATE_NO_WINDOW,
            null(),
            null(),
            &si,
            &mut pi,
        )
    })?;
    let process = Handle(pi.hProcess);
    let _thread = Handle(pi.hThread);
    // SAFETY: waiting on and querying a process handle we own.
    if unsafe { WaitForSingleObject(process.0, INFINITE) } != WAIT_OBJECT_0 {
        return Err(io::Error::last_os_error());
    }
    let mut code = 0u32;
    // SAFETY: as above.
    ok(unsafe { GetExitCodeProcess(process.0, &mut code) })?;
    Ok(code)
}

// ------------------------------------------------------- restricted spawning

/// A process started by [`spawn_restricted`]. Dropping it closes the
/// daemon's handle; the process keeps running.
pub struct RestrictedChild {
    process: Handle,
    pid: u32,
}

// SAFETY: a process handle is a kernel object reference with no thread
// affinity; waiting on it from another thread is allowed.
unsafe impl Send for RestrictedChild {}

impl RestrictedChild {
    pub fn id(&self) -> u32 {
        self.pid
    }

    /// Wait for the process to exit and return its exit code.
    pub fn wait(&self) -> io::Result<u32> {
        // SAFETY: waiting on and querying a process handle we own.
        if unsafe { WaitForSingleObject(self.process.0, INFINITE) } != WAIT_OBJECT_0 {
            return Err(io::Error::last_os_error());
        }
        let mut code = 0u32;
        // SAFETY: as above.
        ok(unsafe { GetExitCodeProcess(self.process.0, &mut code) })?;
        Ok(code)
    }
}

/// Quote one argument the way the Microsoft C runtime parses it back.
fn quote_arg(arg: &str, out: &mut String) {
    if !arg.is_empty() && !arg.contains([' ', '\t', '\n', '\u{b}', '"']) {
        out.push_str(arg);
        return;
    }
    out.push('"');
    let mut backslashes = 0usize;
    for c in arg.chars() {
        match c {
            '\\' => backslashes += 1,
            '"' => {
                out.extend(std::iter::repeat_n('\\', backslashes * 2 + 1));
                out.push('"');
                backslashes = 0;
            }
            c => {
                out.extend(std::iter::repeat_n('\\', backslashes));
                out.push(c);
                backslashes = 0;
            }
        }
    }
    out.extend(std::iter::repeat_n('\\', backslashes * 2));
    out.push('"');
}

/// The command line for `program args…`.
pub fn command_line(program: &str, args: &[String]) -> String {
    let mut s = String::new();
    quote_arg(program, &mut s);
    for a in args {
        s.push(' ');
        quote_arg(a, &mut s);
    }
    s
}

/// This process's user SID, as a heap copy.
fn own_user_sid() -> io::Result<Vec<u8>> {
    let mut tok: HANDLE = null_mut();
    // SAFETY: pseudo-handle; `tok` receives a handle we wrap and close.
    ok(unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut tok) })?;
    let tok = Handle(tok);
    let mut buf = vec![0u8; 256];
    let mut len = 0u32;
    // SAFETY: `buf` is writable for `buf.len()` bytes; the API writes a
    // TOKEN_USER (whose SID points into the same buffer) and its length.
    ok(unsafe {
        GetTokenInformation(
            tok.0,
            TokenUser,
            buf.as_mut_ptr().cast(),
            buf.len() as u32,
            &mut len,
        )
    })?;
    // SAFETY: the buffer holds a TOKEN_USER written by the API above and is
    // at least that large; read it unaligned.
    let tu: TOKEN_USER = unsafe { std::ptr::read_unaligned(buf.as_ptr().cast()) };
    // SAFETY: the SID pointer is valid while `buf` lives (it points into it).
    let sid_len = unsafe { GetLengthSid(tu.User.Sid) } as usize;
    // SAFETY: as above; the bytes are copied out before `buf` goes away.
    let sid = unsafe { std::slice::from_raw_parts(tu.User.Sid.cast::<u8>(), sid_len) }.to_vec();
    Ok(sid)
}

fn win32(r: u32) -> io::Result<()> {
    if r == 0 {
        Ok(())
    } else {
        Err(io::Error::from_raw_os_error(r as i32))
    }
}

/// Give `sid` full access to `obj` (a window station or desktop handle),
/// keeping the existing entries.
fn grant_window_object(obj: HANDLE, sid: &mut [u8]) -> io::Result<()> {
    let mut old: *mut ACL = null_mut();
    let mut sd: PSECURITY_DESCRIPTOR = null_mut();
    // SAFETY: `obj` is a window-object handle; the out-pointers are valid;
    // the returned security descriptor is freed with LocalFree below.
    win32(unsafe {
        GetSecurityInfo(
            obj,
            SE_WINDOW_OBJECT,
            DACL_SECURITY_INFORMATION,
            null_mut(),
            null_mut(),
            &mut old,
            null_mut(),
            &mut sd,
        )
    })?;
    let ea = EXPLICIT_ACCESS_W {
        grfAccessPermissions: GENERIC_ALL,
        grfAccessMode: GRANT_ACCESS,
        grfInheritance: NO_INHERITANCE,
        Trustee: TRUSTEE_W {
            pMultipleTrustee: null_mut(),
            MultipleTrusteeOperation: NO_MULTIPLE_TRUSTEE,
            TrusteeForm: TRUSTEE_IS_SID,
            TrusteeType: TRUSTEE_IS_USER,
            ptstrName: sid.as_mut_ptr().cast(),
        },
    };
    let mut new: *mut ACL = null_mut();
    // SAFETY: `ea` names a valid SID that outlives the call; `old` is the
    // DACL inside `sd` (still allocated); `new` receives a LocalAlloc'd ACL.
    let r = win32(unsafe { SetEntriesInAclW(1, &ea, old, &mut new) }).and_then(|()| {
        // SAFETY: `obj` is our own process's window object; `new` is a
        // valid ACL built above.
        let r = win32(unsafe {
            SetSecurityInfo(
                obj,
                SE_WINDOW_OBJECT,
                DACL_SECURITY_INFORMATION,
                null_mut(),
                null_mut(),
                new,
                null(),
            )
        });
        // SAFETY: `new` was allocated by SetEntriesInAclW.
        unsafe { LocalFree(new.cast()) };
        r
    });
    // SAFETY: `sd` was allocated by GetSecurityInfo.
    unsafe { LocalFree(sd.cast()) };
    r
}

/// Let processes with our restricted token open this process's window
/// station and desktop. In a service session those grant Administrators,
/// which the restricted token makes deny-only, so a restricted child fails
/// to start with STATUS_DLL_INIT_FAILED. Granting our own user SID (which
/// the restricted token keeps) fixes that without widening access to
/// anyone else. Done once per process.
pub fn grant_desktop_access() -> io::Result<()> {
    static DONE: std::sync::OnceLock<Result<(), String>> = std::sync::OnceLock::new();
    DONE.get_or_init(|| {
        let mut sid = own_user_sid().map_err(|e| e.to_string())?;
        // SAFETY: plain calls returning handles owned by the system (they
        // must not be closed).
        let (ws, desk) = unsafe {
            (
                GetProcessWindowStation(),
                GetThreadDesktop(GetCurrentThreadId()),
            )
        };
        if ws.is_null() || desk.is_null() {
            return Err(io::Error::last_os_error().to_string());
        }
        grant_window_object(ws, &mut sid).map_err(|e| format!("window station: {e}"))?;
        grant_window_object(desk, &mut sid).map_err(|e| format!("desktop: {e}"))
    })
    .clone()
    .map_err(io::Error::other)
}

/// Start `program args…` with the restricted token, detached (own process
/// group, no console), stdin closed and stdout/stderr appended to `log`.
/// Only `log`'s handle is inherited. `breakaway` asks to leave the daemon's
/// job; callers retry without it on "access denied".
pub fn spawn_restricted(
    program: &str,
    args: &[String],
    log: &std::fs::File,
    breakaway: bool,
) -> io::Result<RestrictedChild> {
    use std::os::windows::io::AsRawHandle;

    grant_desktop_access()?;
    let token = restricted_token()?;
    let app = wide(program);
    let mut cmd = wide(&command_line(program, args));

    // An inheritable duplicate of the log handle, closed after the spawn.
    let mut out: HANDLE = null_mut();
    // SAFETY: the source handle is `log`'s, open for this call; the
    // duplicate is inheritable and wrapped so it gets closed.
    ok(unsafe {
        DuplicateHandle(
            GetCurrentProcess(),
            log.as_raw_handle() as HANDLE,
            GetCurrentProcess(),
            &mut out,
            0,
            1,
            DUPLICATE_SAME_ACCESS,
        )
    })?;
    let out = Handle(out);

    // A one-entry attribute list restricting inheritance to `out`.
    let mut size = 0usize;
    // SAFETY: the documented size query (null list, one attribute); it
    // "fails" with ERROR_INSUFFICIENT_BUFFER by design.
    unsafe { InitializeProcThreadAttributeList(null_mut(), 1, 0, &mut size) };
    // usize-aligned storage for the opaque list.
    let mut attr_buf = vec![0usize; size.div_ceil(size_of::<usize>())];
    let attrs: LPPROC_THREAD_ATTRIBUTE_LIST = attr_buf.as_mut_ptr().cast();
    // SAFETY: `attr_buf` is at least `size` bytes, as the query asked.
    ok(unsafe { InitializeProcThreadAttributeList(attrs, 1, 0, &mut size) })?;
    let handles = [out.0];
    let spawned = (|| {
        // SAFETY: `attrs` is initialised; `handles` outlives the spawn.
        ok(unsafe {
            UpdateProcThreadAttribute(
                attrs,
                0,
                PROC_THREAD_ATTRIBUTE_HANDLE_LIST as usize,
                handles.as_ptr().cast(),
                size_of_val(&handles),
                null_mut(),
                null(),
            )
        })?;
        // SAFETY: zeroed STARTUPINFOEXW with its size set is the documented
        // minimal initialisation; we then set the std handles and list.
        let mut si: STARTUPINFOEXW = unsafe { zeroed() };
        si.StartupInfo.cb = size_of::<STARTUPINFOEXW>() as u32;
        si.StartupInfo.dwFlags = STARTF_USESTDHANDLES;
        si.StartupInfo.hStdOutput = out.0;
        si.StartupInfo.hStdError = out.0;
        si.lpAttributeList = attrs;
        let mut flags = DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP | EXTENDED_STARTUPINFO_PRESENT;
        if breakaway {
            flags |= CREATE_BREAKAWAY_FROM_JOB;
        }
        // SAFETY: out-struct filled by the API.
        let mut pi: PROCESS_INFORMATION = unsafe { zeroed() };
        // SAFETY: the token is a restricted copy of our own primary token
        // (no SeAssignPrimaryToken needed); `app` and `cmd` are
        // NUL-terminated and `cmd` writable; inheritance is limited to `out`
        // by the attribute list; environment and directory are inherited.
        ok(unsafe {
            CreateProcessAsUserW(
                token.0,
                app.as_ptr(),
                cmd.as_mut_ptr(),
                null(),
                null(),
                1,
                flags,
                null(),
                null(),
                &si.StartupInfo,
                &mut pi,
            )
        })?;
        let _thread = Handle(pi.hThread);
        Ok(RestrictedChild {
            process: Handle(pi.hProcess),
            pid: pi.dwProcessId,
        })
    })();
    // SAFETY: `attrs` was initialised above and is no longer used.
    unsafe { DeleteProcThreadAttributeList(attrs) };
    spawned
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn job_limits_apply_to_a_process_and_can_change() {
        let mut child = std::process::Command::new("cmd")
            .args(["/c", "ping -n 30 127.0.0.1 >nul"])
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .spawn()
            .unwrap();
        let limits = JobLimits {
            memory_bytes: Some(512 << 20),
            cpu_rate: Some(2500),
        };
        let mut check = || -> io::Result<()> {
            let job = Job::assign(child.id(), limits)?;
            assert_eq!(job.limits()?, limits);
            let lower = JobLimits {
                memory_bytes: Some(256 << 20),
                cpu_rate: None,
            };
            job.set_limits(lower)?;
            assert_eq!(job.limits()?, lower);
            drop(job);
            // Not kill-on-close: the process outlives our handle.
            assert!(
                child.try_wait()?.is_none(),
                "the process must survive the job handle"
            );
            Ok(())
        };
        let out = check();
        let _ = child.kill();
        let _ = child.wait();
        out.unwrap();
    }

    #[test]
    fn restricted_process_runs() {
        // Holds in service sessions too: grant_desktop_access gives the
        // restricted token a desktop it can open (else 0xC0000142).
        assert_eq!(run_restricted("cmd /c exit 7").unwrap(), 7);
        // `net session` needs administrator rights, which the restricted
        // token drops even when this test runs elevated.
        assert_ne!(run_restricted("cmd /c net session >nul 2>&1").unwrap(), 0);
    }

    #[test]
    fn spawned_output_goes_to_the_log() {
        let log = std::env::temp_dir().join(format!("qui-winsec-{}.log", std::process::id()));
        let f = std::fs::File::create(&log).unwrap();
        let args = ["/c", "echo out& echo err 1>&2& exit 3"].map(String::from);
        let child = spawn_restricted(r"C:\Windows\System32\cmd.exe", &args, &f, false).unwrap();
        assert!(child.id() > 0);
        assert_eq!(child.wait().unwrap(), 3);
        drop(f);
        let out = std::fs::read_to_string(&log).unwrap();
        let _ = std::fs::remove_file(&log);
        assert!(out.contains("out") && out.contains("err"), "log: {out}");
    }

    #[test]
    fn command_line_quoting() {
        let a = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert_eq!(
            command_line("q.exe", &a(&["-a", "b c"])),
            r#"q.exe -a "b c""#
        );
        assert_eq!(
            command_line(r"C:\p q\q.exe", &a(&[""])),
            r#""C:\p q\q.exe" """#
        );
        assert_eq!(command_line("x", &a(&[r#"a"b"#, r"d\"])), r#"x "a\"b" d\"#);
        assert_eq!(command_line("x", &a(&[r"e f\"])), r#"x "e f\\""#);
    }
}
