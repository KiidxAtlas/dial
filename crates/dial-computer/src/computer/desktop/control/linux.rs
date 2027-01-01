//! Event-driven XI2 Escape and physical user-input observation. Wayland has no
//! portable physical-input monitor and uses the host interrupt/native cancellation
//! path instead.
use std::{
    os::{fd::AsRawFd, unix::net::UnixStream},
    sync::Arc,
    thread::{self, JoinHandle},
};

use x11rb::{
    connection::Connection,
    protocol::{
        Event,
        xinput::{ConnectionExt as _, Device, DeviceType, XIEventMask},
        xproto::ConnectionExt as _,
    },
    rust_connection::RustConnection,
};

use super::{EmergencyStop, OperationToken, PhysicalInputState};
use crate::computer::desktop::error::{CoreResult, DesktopError};

pub(super) struct EscapeMonitor {
    context: Arc<PhysicalInputState>,
    stop: Option<UnixStream>,
    thread: Option<JoinHandle<()>>,
}

/// Disarms foreground physical-input interruption when the foreground operation completes.
pub(in super::super) struct Foreground<'a> {
    monitor: &'a EscapeMonitor,
}

impl Drop for Foreground<'_> {
    fn drop(&mut self) {
        self.monitor.context.disarm_foreground();
    }
}

impl EscapeMonitor {
    pub(super) fn foreground(&self, token: &OperationToken) -> CoreResult<Foreground<'_>> {
        token.check()?;
        self.context.arm_foreground(token.generation);
        Ok(Foreground { monitor: self })
    }

    pub(super) fn start(emergency: EmergencyStop) -> CoreResult<Option<Self>> {
        if crate::computer::linux_display::DisplayServer::in_wayland_session() {
            return Ok(None);
        }
        let (stop, stopped) = UnixStream::pair().map_err(failed)?;
        let (ready, receive) = crossbeam_channel::bounded(1);
        let shared = Arc::new(PhysicalInputState::new(emergency));
        let worker_context = shared.clone();
        let worker = thread::Builder::new()
            .name("desktop-escape".into())
            .spawn(move || {
                let result = X11::new().map(|monitor| {
                    let _ = ready.send(Ok(()));
                    monitor.run(&stopped, &worker_context);
                });
                if let Err(error) = result {
                    let _ = ready.send(Err(error));
                }
            })
            .map_err(failed)?;
        let monitor = Self {
            context: shared,
            stop: Some(stop),
            thread: Some(worker),
        };
        receive.recv().map_err(failed)??;
        Ok(Some(monitor))
    }
}

impl Drop for EscapeMonitor {
    fn drop(&mut self) {
        self.stop.take();
        if let Some(worker) = self.thread.take()
            && worker.thread().id() != thread::current().id()
        {
            let _ = worker.join();
        }
    }
}

fn raw_motion_delta(event: &x11rb::protocol::xinput::RawMotionEvent) -> (i64, i64) {
    let mut values = event.axisvalues_raw.iter();
    let mask = event.valuator_mask.first().copied().unwrap_or(0);
    let dx = if mask & 1 != 0 {
        values.next().map_or(0, |value| i64::from(value.integral))
    } else {
        0
    };
    let dy = if mask & 2 != 0 {
        values.next().map_or(0, |value| i64::from(value.integral))
    } else {
        0
    };
    (dx, dy)
}

fn failed(error: impl std::fmt::Display) -> DesktopError {
    DesktopError::permission_denied(format!(
        "cannot monitor physical emergency Escape: {error}; no input was authorized"
    ))
}

fn poll(descriptors: &mut [libc::pollfd]) -> std::io::Result<()> {
    loop {
        // SAFETY: all descriptors are borrowed live for this blocking call.
        if unsafe {
            libc::poll(
                descriptors.as_mut_ptr(),
                descriptors.len() as libc::nfds_t,
                -1,
            )
        } >= 0
        {
            return Ok(());
        }
        let error = std::io::Error::last_os_error();
        if error.kind() != std::io::ErrorKind::Interrupted {
            return Err(error);
        }
    }
}

struct X11 {
    conn: RustConnection,
    escape: u8,
}
impl X11 {
    fn new() -> CoreResult<Self> {
        let (conn, screen) = x11rb::connect(None).map_err(failed)?;
        conn.xinput_xi_query_version(2, 0)
            .map_err(failed)?
            .reply()
            .map_err(failed)?;
        let setup = conn.setup();
        let mapping = conn
            .get_keyboard_mapping(
                setup.min_keycode,
                setup
                    .max_keycode
                    .saturating_sub(setup.min_keycode)
                    .saturating_add(1),
            )
            .map_err(failed)?
            .reply()
            .map_err(failed)?;
        let width = usize::from(mapping.keysyms_per_keycode);
        if width == 0 {
            return Err(failed("the X11 keyboard map is empty"));
        }
        let escape = mapping
            .keysyms
            .chunks(width)
            .position(|row| row.contains(&0xff1b))
            .and_then(|row| setup.min_keycode.checked_add(u8::try_from(row).ok()?))
            .ok_or_else(|| failed("the X11 keymap has no Escape key"))?;
        conn.xinput_xi_select_events(
            setup.roots[screen].root,
            &[x11rb::protocol::xinput::EventMask {
                deviceid: Device::ALL_MASTER.into(),
                mask: vec![
                    XIEventMask::RAW_KEY_PRESS
                        | XIEventMask::RAW_BUTTON_PRESS
                        | XIEventMask::RAW_MOTION,
                ],
            }],
        )
        .map_err(failed)?
        .check()
        .map_err(failed)?;
        conn.flush().map_err(failed)?;
        Ok(Self { conn, escape })
    }

    fn is_physical_device(&self, source_id: u16, expected: DeviceType) -> Option<bool> {
        let devices = self
            .conn
            .xinput_xi_query_device(source_id)
            .ok()
            .and_then(|cookie| cookie.reply().ok())?;
        Some(devices.infos.iter().any(|device| {
            let name = String::from_utf8_lossy(&device.name);
            device.type_ == expected && !name.contains("XTEST") && !name.starts_with("DIAL MPX ")
        }))
    }

    fn run(self, stopped: &UnixStream, context: &PhysicalInputState) {
        let mut descriptors = [
            libc::pollfd {
                fd: stopped.as_raw_fd(),
                events: libc::POLLIN,
                revents: 0,
            },
            libc::pollfd {
                fd: self.conn.stream().as_raw_fd(),
                events: libc::POLLIN,
                revents: 0,
            },
        ];
        loop {
            loop {
                match self.conn.poll_for_event() {
                    Ok(Some(Event::XinputRawKeyPress(event))) => {
                        match self.is_physical_device(event.sourceid, DeviceType::SLAVE_KEYBOARD) {
                            Some(true) => {
                                context.record_physical(event.detail == u32::from(self.escape));
                            }
                            Some(false) => {}
                            None => {
                                context.emergency_cancel();
                                return;
                            }
                        }
                    }
                    Ok(Some(Event::XinputRawButtonPress(event))) => {
                        match self.is_physical_device(event.sourceid, DeviceType::SLAVE_POINTER) {
                            Some(true) => context.record_physical(false),
                            Some(false) => {}
                            None => {
                                context.emergency_cancel();
                                return;
                            }
                        }
                    }
                    Ok(Some(Event::XinputRawMotion(event))) => {
                        match self.is_physical_device(event.sourceid, DeviceType::SLAVE_POINTER) {
                            Some(true) => {
                                let (dx, dy) = raw_motion_delta(&event);
                                context.record_motion_delta(dx, dy);
                            }
                            Some(false) => {}
                            None => {
                                context.emergency_cancel();
                                return;
                            }
                        }
                    }
                    Ok(Some(Event::MappingNotify(_))) => {
                        context.emergency_cancel();
                        return;
                    }
                    Ok(Some(_)) => {}
                    Ok(None) => break,
                    Err(_) => {
                        context.emergency_cancel();
                        return;
                    }
                }
            }
            if poll(&mut descriptors).is_err() {
                context.emergency_cancel();
                return;
            }
            if descriptors[0].revents != 0 {
                return;
            }
            if descriptors[1].revents & (libc::POLLERR | libc::POLLHUP | libc::POLLNVAL) != 0 {
                context.emergency_cancel();
                return;
            }
        }
    }
}
