//! The macOS HAL voice-activity detector runs on echo-cancelled input, with the default
//! output as its reference. Unlike an AVAudioEngine app graph, it can cover external players.
//! See Apple's WWDC23 “What’s new in voice processing”, 11:37, and AudioHardware.h.
use std::sync::{Mutex, MutexGuard};

#[repr(C)]
struct Address {
    selector: u32,
    scope: u32,
    element: u32,
}

const fn address(selector: &[u8; 4], scope: &[u8; 4]) -> Address {
    Address {
        selector: u32::from_be_bytes(*selector),
        scope: u32::from_be_bytes(*scope),
        element: 0,
    }
}

const INPUT: Address = address(b"dIn ", b"glob");
const ENABLE: Address = address(b"vAd+", b"inpt");
const STATE: Address = address(b"vAdS", b"inpt");
const DEVICES: Address = address(b"dev#", b"glob");
const TRANSPORT: Address = address(b"tran", b"glob");
const INPUT_STREAMS: Address = address(b"stm#", b"inpt");
const NAME: Address = address(b"lnam", b"glob");
static DETECTOR: Mutex<()> = Mutex::new(());

#[link(name = "CoreFoundation", kind = "framework")]
unsafe extern "C" {
    fn CFStringGetCString(string: *const (), buffer: *mut u8, size: isize, encoding: u32) -> u8;
    fn CFRelease(object: *const ());
}

#[link(name = "CoreAudio", kind = "framework")]
unsafe extern "C" {
    fn AudioObjectGetPropertyData(
        object: u32,
        property: &Address,
        qualifier_size: u32,
        qualifier: *const (),
        data_size: &mut u32,
        data: *mut u32,
    ) -> i32;
    fn AudioObjectGetPropertyDataSize(
        object: u32,
        property: &Address,
        qualifier_size: u32,
        qualifier: *const (),
        data_size: &mut u32,
    ) -> i32;
    fn AudioObjectSetPropertyData(
        object: u32,
        property: &Address,
        qualifier_size: u32,
        qualifier: *const (),
        data_size: u32,
        data: &u32,
    ) -> i32;
}

fn get(object: u32, property: &Address) -> Option<u32> {
    let mut data = 0;
    let mut size = 4;
    // SAFETY: these HAL properties are UInt32s and the buffer is exactly four bytes.
    let status = unsafe {
        AudioObjectGetPropertyData(object, property, 0, std::ptr::null(), &mut size, &mut data)
    };
    (status == 0 && size == 4).then_some(data)
}

/// The byte size of a variable-length property, or `None` when it cannot be read.
fn size_of(object: u32, property: &Address) -> Option<u32> {
    let mut size = 0;
    // SAFETY: GetPropertyDataSize writes one UInt32; there is no qualifier.
    (unsafe { AudioObjectGetPropertyDataSize(object, property, 0, std::ptr::null(), &mut size) }
        == 0)
        .then_some(size)
}

fn is_bluetooth(device: u32) -> bool {
    // kAudioDeviceTransportTypeBluetooth and kAudioDeviceTransportTypeBluetoothLE.
    matches!(get(device, &TRANSPORT), Some(t) if t == u32::from_be_bytes(*b"blue") || t == u32::from_be_bytes(*b"blea"))
}

fn name(device: u32) -> Option<String> {
    let mut string: *const () = std::ptr::null();
    let mut size = std::mem::size_of::<*const ()>() as u32;
    // SAFETY: the name property is one retained CFStringRef, written into a pointer-sized slot.
    let status = unsafe {
        AudioObjectGetPropertyData(
            device,
            &NAME,
            0,
            std::ptr::null(),
            &mut size,
            (&mut string as *mut *const ()).cast(),
        )
    };
    if status != 0 || string.is_null() {
        return None;
    }
    let mut buffer = [0u8; 256];
    // SAFETY: `string` is a valid CFString we own; the buffer length is passed; 0x0800_0100 is UTF-8.
    let ok = unsafe {
        let ok = CFStringGetCString(
            string,
            buffer.as_mut_ptr(),
            buffer.len() as isize,
            0x0800_0100,
        );
        CFRelease(string);
        ok
    };
    let end = buffer.iter().position(|&b| b == 0)?;
    (ok != 0).then(|| String::from_utf8_lossy(&buffer[..end]).into_owned())
}

/// What playback monitoring should do with the system default microphone.
pub(super) enum MonitorInput {
    /// The default microphone is fine to keep open during playback.
    Default,
    /// The default microphone is a Bluetooth headset; monitor this other microphone instead.
    Other(String),
    /// The default microphone is a Bluetooth headset and there is no other microphone.
    Unavailable,
}

/// Opening a Bluetooth headset's microphone switches it to the low-quality hands-free
/// profile, which degrades and clips the speech being played. Prefer another microphone.
pub(super) fn monitor_input() -> MonitorInput {
    let Some(default) = get(1, &INPUT).filter(|&device| device != 0) else {
        return MonitorInput::Default;
    };
    if !is_bluetooth(default) {
        return MonitorInput::Default;
    }
    let Some(bytes) = size_of(1, &DEVICES) else {
        return MonitorInput::Unavailable;
    };
    let mut devices = vec![0u32; bytes as usize / 4];
    let mut size = (devices.len() * 4) as u32;
    // SAFETY: the device list is an array of UInt32 ids and the buffer holds `size` bytes.
    let status = unsafe {
        AudioObjectGetPropertyData(
            1,
            &DEVICES,
            0,
            std::ptr::null(),
            &mut size,
            devices.as_mut_ptr(),
        )
    };
    if status != 0 {
        return MonitorInput::Unavailable;
    }
    devices.truncate(size as usize / 4);
    let candidates = devices.into_iter().filter(|&device| {
        device != default
            && !is_bluetooth(device)
            && size_of(device, &INPUT_STREAMS).unwrap_or(0) > 0
    });
    // Built-in microphones first, then any other wired or USB input.
    let builtin = u32::from_be_bytes(*b"bltn");
    let mut candidates: Vec<u32> = candidates.collect();
    candidates.sort_by_key(|&device| get(device, &TRANSPORT) != Some(builtin));
    candidates
        .into_iter()
        .find_map(name)
        .map_or(MonitorInput::Unavailable, MonitorInput::Other)
}

fn enable(device: u32, value: u32) -> bool {
    // SAFETY: Enable takes one UInt32 on the input scope; there is no qualifier.
    unsafe { AudioObjectSetPropertyData(device, &ENABLE, 0, std::ptr::null(), 4, &value) == 0 }
}

pub(super) struct Detector {
    device: u32,
    previous: u32,
    _lease: MutexGuard<'static, ()>,
}

impl Detector {
    pub(super) fn start() -> Option<Self> {
        let lease = DETECTOR.try_lock().ok()?;
        let device = get(1, &INPUT)?; // kAudioObjectSystemObject
        if device == 0 {
            return None;
        }
        let previous = get(device, &ENABLE)?;
        if previous == 0 && !enable(device, 1) {
            return None;
        }
        let detector = Self {
            device,
            previous,
            _lease: lease,
        };
        detector.voice()?;
        Some(detector)
    }

    pub(super) fn voice(&self) -> Option<bool> {
        // If the input route moved, do not count unreferenced samples as near-end speech.
        (get(1, &INPUT) == Some(self.device)).then_some(())?;
        get(self.device, &STATE).map(|state| state != 0)
    }
}

impl Drop for Detector {
    fn drop(&mut self) {
        if self.previous == 0 {
            enable(self.device, self.previous);
        }
    }
}

/// The HAL name of the current default microphone, for checking it matches cpal's naming.
#[cfg(test)]
pub(super) fn default_input_name() -> Option<String> {
    get(1, &INPUT).filter(|&device| device != 0).and_then(name)
}
