//! The Win32 half of the browser server's peer check (`browser::peer`, review finding pa1 of wave
//! B1, the owner's answer (б)): the TCP table that names the process holding each end of a
//! loopback connection, and the user that process runs as.
//!
//! Nothing here judges: it reads, and says what it could not read. The judging — and every
//! refusal of what could not be read — is `browser::peer`'s, where it is tested without Windows.

use std::os::windows::io::{AsRawHandle as _, FromRawHandle as _, OwnedHandle};
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU32, Ordering};

use windows::Win32::Foundation::{ERROR_INSUFFICIENT_BUFFER, FILETIME, HANDLE, NO_ERROR};
use windows::Win32::NetworkManagement::IpHelper::{
    GetExtendedTcpTable, MIB_TCPROW_OWNER_MODULE, MIB_TCPTABLE_OWNER_MODULE,
    TCP_TABLE_OWNER_MODULE_CONNECTIONS,
};
use windows::Win32::Networking::WinSock::AF_INET;
use windows::Win32::Security::{
    GetLengthSid, GetTokenInformation, TOKEN_QUERY, TOKEN_USER, TokenUser,
};
use windows::Win32::System::Threading::{
    GetCurrentProcess, GetProcessTimes, OpenProcess, OpenProcessToken,
    PROCESS_QUERY_LIMITED_INFORMATION,
};

use crate::browser::peer::{ROW_BYTES, ROWS_AT, Unproven};

// The layout `browser::peer` parses the table's bytes by is the one Windows writes.
const _: () = assert!(size_of::<MIB_TCPROW_OWNER_MODULE>() == ROW_BYTES);
const _: () = assert!(std::mem::offset_of!(MIB_TCPTABLE_OWNER_MODULE, table) == ROWS_AT);

/// How large the last table was, in bytes: the next read starts there, so that it usually takes
/// one call rather than a size query and a call.
static TABLE_BYTES: AtomicU32 = AtomicU32::new(0);

/// Room for this many more rows than the last read needed: connections come and go between two
/// calls.
const SLACK_ROWS: usize = 16;

/// The IPv4 TCP connections (`TCP_TABLE_OWNER_MODULE_CONNECTIONS`: the owning process's id and
/// the socket's creation time on every row), as the bytes of a `MIB_TCPTABLE_OWNER_MODULE`.
/// `None` when it could not be read. The server binds `127.0.0.1` only, so its connections are
/// all in this table.
pub fn tcp_table() -> Option<Vec<u8>> {
    let mut want = TABLE_BYTES.load(Ordering::Relaxed) as usize + SLACK_ROWS * ROW_BYTES;
    // The table can grow between a size query and the read: a few tries, each as large as the
    // last refusal said, plus room.
    for _ in 0..4 {
        // `u64`s for the rows' 8-byte timestamps' alignment.
        let mut buffer = vec![0_u64; want.div_ceil(size_of::<u64>())];
        let mut size = u32::try_from(buffer.len() * size_of::<u64>()).ok()?;
        // SAFETY: `buffer` is `size` bytes long and outlives the call; `size` is a local.
        let status = unsafe {
            GetExtendedTcpTable(
                Some(buffer.as_mut_ptr().cast()),
                &raw mut size,
                false,
                u32::from(AF_INET.0),
                TCP_TABLE_OWNER_MODULE_CONNECTIONS,
                0,
            )
        };
        if status == NO_ERROR.0 {
            TABLE_BYTES.store(size, Ordering::Relaxed);
            let mut bytes: Vec<u8> = buffer.iter().flat_map(|word| word.to_ne_bytes()).collect();
            bytes.truncate(size as usize);
            return Some(bytes);
        }
        if status != ERROR_INSUFFICIENT_BUFFER.0 {
            return None;
        }
        want = size as usize + SLACK_ROWS * ROW_BYTES;
    }
    None
}

/// What the check needs of one process: its user's SID, as bytes, and when it was created
/// (a `FILETIME` as one number: 100 ns since 1601, UTC).
pub struct Process {
    /// The SID of the process token's user (`TokenUser`), in its binary form.
    pub user: Vec<u8>,
    /// When the process was created.
    pub created: i64,
}

/// The user and creation time of process `pid`: `OpenProcess` with the least access that reads
/// both (`PROCESS_QUERY_LIMITED_INFORMATION`), its times, then its token. A standard user cannot
/// open another account's process at all, so [`Unproven::Process`] is what another user's
/// program usually gives; an elevated process opens, but its token does not
/// ([`Unproven::Token`]).
pub fn process(pid: u32) -> Result<Process, Unproven> {
    // SAFETY: no pointers; the handle is ours from here on.
    let handle = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) }
        .map_err(|_| Unproven::Process)?;
    // SAFETY: `handle` is a fresh handle we own; dropping `process` closes it on every path.
    let process = unsafe { OwnedHandle::from_raw_handle(handle.0) };
    let handle = HANDLE(process.as_raw_handle());
    let (mut created, mut exited, mut kernel, mut user) = (
        FILETIME::default(),
        FILETIME::default(),
        FILETIME::default(),
        FILETIME::default(),
    );
    // SAFETY: a handle we own, and out-pointers to locals.
    unsafe {
        GetProcessTimes(
            handle,
            &raw mut created,
            &raw mut exited,
            &raw mut kernel,
            &raw mut user,
        )
    }
    .map_err(|_| Unproven::Process)?;
    let user = token_user(handle)?;
    Ok(Process {
        user,
        created: filetime(created),
    })
}

/// The SID of this process's own user, read once.
pub fn own_user() -> Option<&'static [u8]> {
    static ME: OnceLock<Option<Vec<u8>>> = OnceLock::new();
    // SAFETY: the pseudo-handle of this process, which needs no closing.
    ME.get_or_init(|| token_user(unsafe { GetCurrentProcess() }).ok())
        .as_deref()
}

/// The user of `process`'s token, as the bytes of its SID. Any failure is [`Unproven::Token`].
fn token_user(process: HANDLE) -> Result<Vec<u8>, Unproven> {
    let mut token = HANDLE::default();
    // SAFETY: a process handle the caller holds for the call, and an out-pointer to a local.
    unsafe { OpenProcessToken(process, TOKEN_QUERY, &raw mut token) }
        .map_err(|_| Unproven::Token)?;
    // SAFETY: `token` is a fresh handle we own; dropping `owned` closes it on every path.
    let owned = unsafe { OwnedHandle::from_raw_handle(token.0) };
    let token = HANDLE(owned.as_raw_handle());
    let mut needed = 0_u32;
    // SAFETY: a size query: no buffer, and an out-pointer to a local. It fails with
    // `ERROR_INSUFFICIENT_BUFFER`, which is the answer.
    let _ = unsafe { GetTokenInformation(token, TokenUser, None, 0, &raw mut needed) };
    if (needed as usize) < size_of::<TOKEN_USER>() {
        return Err(Unproven::Token);
    }
    // `TOKEN_USER` holds a pointer into the same buffer: `u64`s for its alignment.
    let mut buffer = vec![0_u64; (needed as usize).div_ceil(size_of::<u64>())];
    // SAFETY: `buffer` is at least `needed` bytes long and outlives the call.
    unsafe {
        GetTokenInformation(
            token,
            TokenUser,
            Some(buffer.as_mut_ptr().cast()),
            needed,
            &raw mut needed,
        )
    }
    .map_err(|_| Unproven::Token)?;
    // SAFETY: the call above filled the buffer with a `TOKEN_USER` and its SID, suitably aligned;
    // the SID lies inside the buffer, which lives until the copy below is made.
    let sid = unsafe { (*buffer.as_ptr().cast::<TOKEN_USER>()).User.Sid };
    if sid.0.is_null() {
        return Err(Unproven::Token);
    }
    // SAFETY: `sid` points at a valid SID inside `buffer`.
    let length = unsafe { GetLengthSid(sid) } as usize;
    let inside = (sid.0 as usize)
        .checked_sub(buffer.as_ptr() as usize)
        .and_then(|start| start.checked_add(length))
        .is_some_and(|end| end <= buffer.len() * size_of::<u64>());
    if length == 0 || !inside {
        return Err(Unproven::Token);
    }
    // SAFETY: `length` bytes from `sid`, which the check above keeps inside `buffer`.
    Ok(unsafe { std::slice::from_raw_parts(sid.0.cast::<u8>(), length) }.to_vec())
}

/// A `FILETIME` as one number.
fn filetime(time: FILETIME) -> i64 {
    (i64::from(time.dwHighDateTime) << 32) | i64::from(time.dwLowDateTime)
}
