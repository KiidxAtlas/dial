use std::{
    cell::{Cell, UnsafeCell},
    io::{self, Read, Write},
    os::windows::io::{AsHandle, AsRawHandle, BorrowedHandle, FromRawHandle, OwnedHandle},
    ptr,
    sync::{Arc, Mutex},
    time::Duration,
};
use windows_sys::Win32::{
    Foundation::{
        ERROR_BROKEN_PIPE, ERROR_IO_INCOMPLETE, ERROR_IO_PENDING, ERROR_NO_DATA, ERROR_NOT_FOUND,
        ERROR_PIPE_CONNECTED, ERROR_PIPE_NOT_CONNECTED, HANDLE, WAIT_OBJECT_0, WAIT_TIMEOUT,
    },
    Storage::FileSystem::{ReadFile, WriteFile},
    System::{
        IO::{CancelIoEx, GetOverlappedResult, OVERLAPPED},
        Pipes::{ConnectNamedPipe, PeekNamedPipe},
        Threading::{CreateEventW, INFINITE, WaitForSingleObject},
    },
};

fn ended(error: &io::Error) -> bool {
    error.raw_os_error().is_some_and(|code| {
        [ERROR_BROKEN_PIPE, ERROR_NO_DATA, ERROR_PIPE_NOT_CONNECTED].contains(&(code as u32))
    })
}

struct Request {
    event: OwnedHandle,
    operation: UnsafeCell<OVERLAPPED>,
}
impl Request {
    fn new() -> io::Result<Self> {
        // SAFETY: null security/name request an unnamed, non-inheritable event. A manual-reset
        // event belongs to this operation alone, so sibling reads/writes cannot wake it.
        let event = unsafe { CreateEventW(ptr::null(), 1, 0, ptr::null()) };
        if event.is_null() {
            return Err(io::Error::last_os_error());
        }
        Ok(Self {
            // SAFETY: the successful call returned a new owned event handle.
            event: unsafe { OwnedHandle::from_raw_handle(event) },
            operation: UnsafeCell::new(OVERLAPPED {
                hEvent: event,
                ..OVERLAPPED::default()
            }),
        })
    }

    fn result(&self, pipe: HANDLE, wait: bool) -> io::Result<usize> {
        let mut len = 0;
        // SAFETY: callers retain the issued request, event, pipe and buffer through completion.
        if unsafe { GetOverlappedResult(pipe, self.operation.get(), &mut len, i32::from(wait)) }
            == 0
        {
            return Err(io::Error::last_os_error());
        }
        Ok(len as usize)
    }

    fn cancel_and_drain(&self, pipe: HANDLE) {
        // SAFETY: only cancel this live request. Even if cancellation raced with completion or
        // another cancellation, wait until completion before freeing its event or buffer.
        unsafe { CancelIoEx(pipe, self.operation.get()) };
        let _ = self.result(pipe, true);
    }

    fn wait(&self, pipe: HANDLE, timeout: Option<Duration>) -> io::Result<usize> {
        let ms = timeout.map_or(INFINITE, |limit| {
            // Round up so a positive sub-millisecond budget remains a timed wait.
            limit
                .as_nanos()
                .div_ceil(1_000_000)
                .min(u128::from(INFINITE - 1)) as u32
        });
        // SAFETY: request owns this event and holds it until completion.
        match unsafe { WaitForSingleObject(self.event.as_raw_handle(), ms) } {
            WAIT_OBJECT_0 => self.result(pipe, true),
            status => {
                let error = if status == WAIT_TIMEOUT {
                    io::ErrorKind::TimedOut.into()
                } else {
                    io::Error::last_os_error()
                };
                self.cancel_and_drain(pipe);
                Err(error)
            }
        }
    }
}

/// An accept operation on one fresh, overlapped named pipe server instance.
/// Dropping it cancels and drains incomplete accepts before releasing their storage.
pub struct PendingPipeConnection {
    pipe: Option<OwnedHandle>,
    pending: Option<Box<Request>>,
}
impl PendingPipeConnection {
    pub fn new(pipe: OwnedHandle) -> io::Result<Self> {
        // Keep OVERLAPPED at a stable address when the listener or request moves.
        let request = Box::new(Request::new()?);
        // SAFETY: request storage and the owned server handle outlive pending I/O.
        let pending =
            if unsafe { ConnectNamedPipe(pipe.as_raw_handle(), request.operation.get()) } == 0 {
                let error = io::Error::last_os_error();
                match error.raw_os_error().map(|code| code as u32) {
                    Some(ERROR_IO_PENDING) => Some(request),
                    // A client may already have opened this instance (and even quit).
                    Some(ERROR_PIPE_CONNECTED | ERROR_NO_DATA) => None,
                    _ => return Err(error),
                }
            } else {
                None
            };
        Ok(Self {
            pipe: Some(pipe),
            pending,
        })
    }

    /// Take a connected instance, or return `None` without blocking while it waits for a client.
    pub fn poll(&mut self) -> io::Result<Option<OwnedHandle>> {
        if let Some(request) = &self.pending {
            let Some(pipe) = &self.pipe else {
                return Ok(None);
            };
            match request.result(pipe.as_raw_handle(), false) {
                Ok(_) => {}
                Err(error) if error.raw_os_error() == Some(ERROR_IO_INCOMPLETE as i32) => {
                    return Ok(None);
                }
                Err(error) if ended(&error) => {}
                Err(error) => return Err(error),
            }
            self.pending = None;
        }
        Ok(self.pipe.take())
    }
}
impl Drop for PendingPipeConnection {
    fn drop(&mut self) {
        if let (Some(pipe), Some(request)) = (&self.pipe, &self.pending) {
            request.cancel_and_drain(pipe.as_raw_handle());
        }
    }
}

#[derive(Debug)]
struct Connection {
    pipe: OwnedHandle,
    // Serialize issuance against shutdown, not completion: duplex reads and writes may wait
    // at once. No operation can slip in after the shutdown flag and escape cancellation.
    closed: Mutex<bool>,
}

/// Timed duplex I/O for an already-open, overlapped byte-mode named pipe.
/// Clones share the handle and cancellation state, with independent I/O timeout settings.
#[derive(Clone, Debug)]
pub struct WindowsPipeStream {
    connection: Arc<Connection>,
    read_timeout: Cell<Option<Duration>>,
    write_timeout: Cell<Option<Duration>>,
}
impl WindowsPipeStream {
    pub fn new(pipe: OwnedHandle) -> Self {
        Self {
            connection: Arc::new(Connection {
                pipe,
                closed: Mutex::new(false),
            }),
            read_timeout: Cell::new(None),
            write_timeout: Cell::new(None),
        }
    }

    pub fn try_clone(&self) -> io::Result<Self> {
        Ok(self.clone())
    }

    pub fn set_read_timeout(&self, timeout: Option<Duration>) -> io::Result<()> {
        check_timeout(timeout)?;
        self.read_timeout.set(timeout);
        Ok(())
    }

    pub fn set_write_timeout(&self, timeout: Option<Duration>) -> io::Result<()> {
        check_timeout(timeout)?;
        self.write_timeout.set(timeout);
        Ok(())
    }

    pub fn has_inbound(&self) -> io::Result<bool> {
        let mut available = 0;
        // SAFETY: pipe remains live and available is writable output; no data is consumed.
        if unsafe {
            PeekNamedPipe(
                self.as_handle().as_raw_handle(),
                ptr::null_mut(),
                0,
                ptr::null_mut(),
                &mut available,
                ptr::null_mut(),
            )
        } == 0
        {
            let error = io::Error::last_os_error();
            return if ended(&error) { Ok(true) } else { Err(error) };
        }
        Ok(available != 0)
    }

    pub fn shutdown(&self) -> io::Result<()> {
        let mut closed = self.connection.closed.lock().unwrap();
        *closed = true;
        // SAFETY: the shared pipe is live. I/O callers retain and drain their own requests;
        // CancelIoEx wakes both halves without closing the handle out from under those calls.
        if unsafe { CancelIoEx(self.as_handle().as_raw_handle(), ptr::null()) } == 0 {
            let error = io::Error::last_os_error();
            if error.raw_os_error() != Some(ERROR_NOT_FOUND as i32) {
                return Err(error);
            }
        }
        Ok(())
    }

    fn transfer(&self, buf: Transfer<'_>) -> io::Result<usize> {
        let len = match &buf {
            Transfer::Read(bytes) => bytes.len(),
            Transfer::Write(bytes) => bytes.len(),
        };
        if len == 0 {
            return Ok(0);
        }
        let len = len.min(u32::MAX as usize) as u32;
        let request = Request::new()?;
        let pipe = self.as_handle().as_raw_handle();
        let timeout = match &buf {
            Transfer::Read(_) => self.read_timeout.get(),
            Transfer::Write(_) => self.write_timeout.get(),
        };
        let issued = {
            let closed = self.connection.closed.lock().unwrap();
            if *closed {
                return Err(io::ErrorKind::BrokenPipe.into());
            }
            // SAFETY: the stream keeps pipe live, and the borrowed buffer and request stay live and
            // unmoved until completion (including cancellation). Only the read buffer is writable.
            let issued = unsafe {
                match buf {
                    Transfer::Read(bytes) => ReadFile(
                        pipe,
                        bytes.as_mut_ptr(),
                        len,
                        ptr::null_mut(),
                        request.operation.get(),
                    ),
                    Transfer::Write(bytes) => WriteFile(
                        pipe,
                        bytes.as_ptr(),
                        len,
                        ptr::null_mut(),
                        request.operation.get(),
                    ),
                }
            };
            if issued != 0 {
                Ok(())
            } else {
                Err(io::Error::last_os_error())
            }
        };
        match issued {
            Ok(()) => request.result(pipe, true),
            Err(error) if error.raw_os_error() == Some(ERROR_IO_PENDING as i32) => {
                request.wait(pipe, timeout)
            }
            Err(error) => Err(error),
        }
    }
}
fn check_timeout(timeout: Option<Duration>) -> io::Result<()> {
    if timeout.is_some_and(|limit| limit.is_zero()) {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    Ok(())
}

enum Transfer<'a> {
    Read(&'a mut [u8]),
    Write(&'a [u8]),
}
impl AsHandle for WindowsPipeStream {
    fn as_handle(&self) -> BorrowedHandle<'_> {
        self.connection.pipe.as_handle()
    }
}
impl Read for WindowsPipeStream {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        match self.transfer(Transfer::Read(buf)) {
            Err(error) if ended(&error) || error.kind() == io::ErrorKind::BrokenPipe => Ok(0),
            result => result,
        }
    }
}
impl Write for WindowsPipeStream {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.transfer(Transfer::Write(buf))
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}
