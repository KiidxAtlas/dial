//! Owner-only local pipe listener and server-end client-identity primitives.
use super::fs::{exact_user_security_descriptor, token_is_current_user};
use dial_local_ipc::PendingPipeConnection;
pub use dial_local_ipc::WindowsPipeStream;
use std::{
    io, mem,
    os::windows::io::{AsRawHandle, BorrowedHandle, FromRawHandle, OwnedHandle},
    ptr,
};
use windows_sys::Win32::{
    Foundation::{ERROR_NO_TOKEN, INVALID_HANDLE_VALUE},
    Security::{RevertToSelf, SECURITY_ATTRIBUTES, TOKEN_QUERY},
    Storage::FileSystem::{
        FILE_FLAG_FIRST_PIPE_INSTANCE, FILE_FLAG_OVERLAPPED, PIPE_ACCESS_DUPLEX,
    },
    System::{
        Pipes::{
            CreateNamedPipeW, GetNamedPipeClientProcessId, GetNamedPipeInfo,
            ImpersonateNamedPipeClient, PIPE_READMODE_BYTE, PIPE_REJECT_REMOTE_CLIENTS,
            PIPE_SERVER_END, PIPE_TYPE_BYTE, PIPE_UNLIMITED_INSTANCES,
        },
        Threading::{GetCurrentThread, OpenThreadToken},
    },
};

/// Reserve a local, duplex byte pipe exclusively to this user's SID. `nonce` must be a
/// freshly generated random value. Colliding names fail rather than joining a pre-existing pipe;
/// remote clients are rejected at the listener. The handle is non-inheritable and uses overlapped
/// I/O. This only reserves the first and sole instance; it does not accept or authenticate a peer,
/// implement timed I/O, or make it safe to publish discovery information.
///
/// # Errors
/// Returns an OS error if the owner-only security descriptor cannot be constructed or the pipe
/// cannot be created with all requested restrictions.
pub fn reserve_private_pipe(nonce: [u8; 16]) -> io::Result<(String, OwnedHandle)> {
    let address = format!(r"\\.\pipe\dial-rpc-{}", crate::hex(&nonce));
    let pipe = create_private_instance(&address, 1, true)?;
    Ok((address, pipe))
}

fn create_private_instance(address: &str, instances: u32, first: bool) -> io::Result<OwnedHandle> {
    let path: Vec<u16> = address.encode_utf16().chain(Some(0)).collect();
    let descriptor = exact_user_security_descriptor()?;
    let attributes = SECURITY_ATTRIBUTES {
        nLength: mem::size_of::<SECURITY_ATTRIBUTES>() as u32,
        lpSecurityDescriptor: descriptor.0,
        bInheritHandle: 0,
    };
    // SAFETY: path is NUL-terminated; attributes and its native security descriptor remain live
    // for the call. The flags request local-only, non-inherited, first-instance overlapped I/O.
    let pipe = unsafe {
        CreateNamedPipeW(
            path.as_ptr(),
            PIPE_ACCESS_DUPLEX
                | FILE_FLAG_OVERLAPPED
                | if first {
                    FILE_FLAG_FIRST_PIPE_INSTANCE
                } else {
                    0
                },
            PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_REJECT_REMOTE_CLIENTS,
            instances,
            4096,
            4096,
            0,
            &attributes,
        )
    };
    if pipe == INVALID_HANDLE_VALUE {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: successful CreateNamedPipeW transferred one live, fresh server handle.
    Ok(unsafe { OwnedHandle::from_raw_handle(pipe) })
}

/// Own a continuously reserved pipe address. Only a successful first-instance creation can
/// launch a listener. Before handing a peer off, arm the next instance while the current
/// handle still owns the address. Every instance retains the same local-only SID and ACL.
pub struct PrivatePipeListener {
    address: String,
    pending: PendingPipeConnection,
}
impl PrivatePipeListener {
    pub fn bind(nonce: [u8; 16]) -> io::Result<Self> {
        // The broker bounds pending handshakes separately from attached sessions.
        let address = format!(r"\\.\pipe\dial-rpc-{}", crate::hex(&nonce));
        let pending = PendingPipeConnection::new(create_private_instance(
            &address,
            PIPE_UNLIMITED_INSTANCES,
            true,
        )?)?;
        Ok(Self { address, pending })
    }

    pub fn address(&self) -> &str {
        &self.address
    }

    pub fn accept(&mut self) -> io::Result<WindowsPipeStream> {
        let pipe = self.pending.poll()?.ok_or(io::ErrorKind::WouldBlock)?;
        self.pending = PendingPipeConnection::new(create_private_instance(
            &self.address,
            PIPE_UNLIMITED_INSTANCES,
            false,
        )?)?;
        Ok(WindowsPipeStream::new(pipe))
    }
}

/// Verify that the last message read from this server instance came from this process's
/// exact user SID; return the kernel-reported client PID for that connection. Before calling,
/// read a non-secret preamble from the client, without processing any RPC or accepting its
/// credentials. Serialize the preamble, verification and disconnect on this pipe instance.
/// This does not authenticate the server to the client or validate an expected child launch.
///
/// # Errors
/// Rejects non-server handles, anonymous or foreign clients, and threads already impersonating.
pub fn same_user_pipe_client_pid(pipe: BorrowedHandle<'_>) -> io::Result<u32> {
    let pipe = pipe.as_raw_handle();
    let mut flags = 0;
    // SAFETY: the pipe handle is borrowed for this call and flags is writable. The other
    // output pointers are optional and need not be supplied.
    if unsafe {
        GetNamedPipeInfo(
            pipe,
            &mut flags,
            ptr::null_mut(),
            ptr::null_mut(),
            ptr::null_mut(),
        )
    } == 0
    {
        return Err(io::Error::last_os_error());
    }
    if flags & PIPE_SERVER_END == 0 {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    let mut pid = 0;
    // SAFETY: pipe remains live and pid is writable output storage.
    if unsafe { GetNamedPipeClientProcessId(pipe, &mut pid) } == 0 {
        return Err(io::Error::last_os_error());
    }
    if pid == 0 {
        return Err(io::ErrorKind::PermissionDenied.into());
    }

    // Never replace a caller's existing thread token or silently revert it to the process token.
    match query_thread_token() {
        Ok(_) => return Err(io::ErrorKind::PermissionDenied.into()),
        Err(error) if error.raw_os_error() == Some(ERROR_NO_TOKEN as i32) => {}
        Err(error) => return Err(error),
    }
    // SAFETY: pipe is a live server handle. On success a same-thread guard restores the prior
    // non-impersonating context before any result can be returned or application work performed.
    if unsafe { ImpersonateNamedPipeClient(pipe) } == 0 {
        return Err(io::Error::last_os_error());
    }
    let peer = {
        let _scope = Revert;
        query_thread_token()?
    };
    if !token_is_current_user(&peer)? {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    Ok(pid)
}

fn query_thread_token() -> io::Result<OwnedHandle> {
    let mut token = ptr::null_mut();
    // SAFETY: GetCurrentThread returns a live pseudo handle, and token is writable. Open as
    // self allows inspection even if the client requested identification-level impersonation.
    if unsafe { OpenThreadToken(GetCurrentThread(), TOKEN_QUERY, 1, &mut token) } == 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: successful OpenThreadToken transferred one fresh owned handle.
    Ok(unsafe { OwnedHandle::from_raw_handle(token) })
}

struct Revert;
impl Drop for Revert {
    fn drop(&mut self) {
        // SAFETY: created only after the current thread successfully impersonated the client.
        if unsafe { RevertToSelf() } == 0 {
            // The thread must not continue handling requests under another principal.
            std::process::abort();
        }
    }
}

#[cfg(test)]
mod tests;
