//! WebKit draws pages at about 60 frames a second even on a 120 Hz screen, which makes motion look
//! coarse beside native apps. Its own preference lifts that limit.

use std::ffi::c_void;

use objc2::rc::Retained;
use objc2::runtime::{AnyClass, AnyObject, Bool};
use objc2::{msg_send, sel};
use objc2_foundation::{NSArray, NSString};

const LIMIT: &str = "PreferPageRenderingUpdatesNear60FPSEnabled";

/// Let `window` draw at the screen's own rate. Does nothing if this WebKit lacks the preference.
pub fn follow_screen<R: tauri::Runtime>(window: &tauri::WebviewWindow<R>) {
    let result = window.with_webview(|platform| {
        // SAFETY: on macOS the platform webview is a live `WKWebView`, and `with_webview` runs
        // this on the main thread.
        unsafe { lift_limit(platform.inner()) };
    });
    if let Err(error) = result {
        eprintln!("Could not match the screen's refresh rate: {error}");
    }
}

/// Returns whether the limit was lifted. The preference is not in WebKit's public headers, so each
/// method is looked up before it is called.
///
/// # Safety
/// `web` must be a live `WKWebView`, on the main thread.
unsafe fn lift_limit(web: *mut c_void) -> bool {
    let Some(class) = AnyClass::get(c"WKPreferences") else {
        return false;
    };
    // SAFETY: the caller guarantees `web`; the other receivers come from WebKit and are checked
    // for the methods that are not public.
    unsafe {
        let web = &*web.cast::<AnyObject>();
        let configuration: Retained<AnyObject> = msg_send![web, configuration];
        let preferences: Retained<AnyObject> = msg_send![&*configuration, preferences];
        let lists: Bool = msg_send![class, respondsToSelector: sel!(_features)];
        let sets: Bool =
            msg_send![&*preferences, respondsToSelector: sel!(_setEnabled:forFeature:)];
        if !lists.as_bool() || !sets.as_bool() {
            return false;
        }
        let features: Retained<NSArray<AnyObject>> = msg_send![class, _features];
        for feature in features.iter() {
            let named: Bool = msg_send![&*feature, respondsToSelector: sel!(key)];
            if !named.as_bool() {
                return false;
            }
            let key: Retained<NSString> = msg_send![&*feature, key];
            if key.to_string() == LIMIT {
                let _: () = msg_send![&*preferences, _setEnabled: Bool::NO, forFeature: &*feature];
                return true;
            }
        }
    }
    false
}
