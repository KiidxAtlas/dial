use super::{query_thread_token, reserve_private_pipe, same_user_pipe_client_pid};
use crate::platform::windows::fs;
use std::{
    fs::{File, OpenOptions},
    io::{self, Write},
    os::windows::{
        fs::OpenOptionsExt,
        io::{AsHandle, AsRawHandle},
    },
    process,
};
use windows_sys::Win32::{
    Foundation::{ERROR_ACCESS_DENIED, ERROR_IO_PENDING, ERROR_NO_TOKEN, ERROR_PIPE_BUSY},
    Storage::FileSystem::{
        ReadFile, SECURITY_ANONYMOUS, SECURITY_IDENTIFICATION, SECURITY_SQOS_PRESENT,
    },
    System::IO::{GetOverlappedResult, OVERLAPPED},
};

#[test]
fn private_pipe_reservation_is_exclusive_and_released_on_drop() {
    // The process ID isolates concurrent executions of this test; production callers use randomness.
    let mut nonce = [0; 16];
    nonce[..4].copy_from_slice(&process::id().to_le_bytes());
    let (address, handle) = reserve_private_pipe(nonce).unwrap();
    let server = File::from(handle);
    assert!(fs::is_owner_only(&server).unwrap());
    let error = reserve_private_pipe(nonce).unwrap_err();
    // Windows can reject either the first-instance flag or the one-instance limit.
    assert!(
        error.raw_os_error().is_some_and(|code| {
            code == ERROR_ACCESS_DENIED as i32 || code == ERROR_PIPE_BUSY as i32
        }),
        "unexpected duplicate reservation error: {error:?}"
    );

    drop(server);
    let (reopened, _server) = reserve_private_pipe(nonce).unwrap();
    assert_eq!(address, reopened);
}

#[test]
fn client_attestation_requires_an_identifiable_peer_and_restores_the_thread() {
    for (index, (qos, same_user)) in [(SECURITY_IDENTIFICATION, true), (SECURITY_ANONYMOUS, false)]
        .into_iter()
        .enumerate()
    {
        let mut nonce = [0; 16];
        nonce[..4].copy_from_slice(&process::id().to_le_bytes());
        nonce[4] = (index + 1) as u8;
        let (address, server) = reserve_private_pipe(nonce).unwrap();
        // A client can open the instance before ConnectNamedPipe. Its bounded preamble fits
        // entirely in the pipe buffer, so no worker thread or external process is needed.
        let mut client = OpenOptions::new()
            .read(true)
            .write(true)
            .security_qos_flags(SECURITY_SQOS_PRESENT | qos)
            .open(address)
            .unwrap();
        client.write_all(b"D").unwrap();

        let mut byte = 0_u8;
        let mut used = 0;
        let mut request = OVERLAPPED::default();
        // SAFETY: a single overlapped operation borrows the live server and writable byte and
        // request. If it goes pending, GetOverlappedResult waits before locals can be released.
        if unsafe {
            ReadFile(
                server.as_raw_handle(),
                &mut byte,
                1,
                &mut used,
                &mut request,
            )
        } == 0
        {
            assert_eq!(
                io::Error::last_os_error().raw_os_error(),
                Some(ERROR_IO_PENDING as i32)
            );
            // SAFETY: all locals from ReadFile remain live, with no other request on the handle.
            assert_ne!(
                unsafe { GetOverlappedResult(server.as_raw_handle(), &request, &mut used, 1) },
                0
            );
        }
        assert_eq!((used, byte), (1, b'D'));

        let result = same_user_pipe_client_pid(server.as_handle());
        if same_user {
            assert_eq!(result.unwrap(), process::id());
        } else {
            assert!(result.is_err());
        }
        assert_eq!(
            query_thread_token().unwrap_err().raw_os_error(),
            Some(ERROR_NO_TOKEN as i32)
        );
        assert!(same_user_pipe_client_pid(client.as_handle()).is_err());
    }
}
