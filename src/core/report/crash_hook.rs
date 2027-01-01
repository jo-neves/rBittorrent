//! Notices crashes that Rust can't see, such as in libtorrent.
//!
//! The only file outside `src/libtorrent` that may use `unsafe`. Keep everything else out of it.
#![allow(unsafe_code)]

use anyhow::{Context, Result};
use crash_handler::{CrashContext, CrashEventResult, CrashHandler, make_crash_event};
use minidumper::Client;

/// Asks `helper`, the process with the id `helper_id`, to capture this process if it crashes. Stops
/// once the result is dropped.
pub fn attach(helper: Client, helper_id: u32) -> Result<CrashHandler> {
    // SAFETY: this runs in a process that is already broken, possibly while the crashed thread
    // holds a lock. It only sends the context, which needs neither memory nor locks, to the
    // helper, and waits for the answer.
    let event = unsafe {
        make_crash_event(move |context: &CrashContext| {
            // If the helper is gone, the system still ends the app as usual.
            CrashEventResult::Handled(helper.request_dump(context).is_ok())
        })
    };
    let handler = CrashHandler::attach(event).context("We couldn't watch for crashes")?;
    // By default, Linux only lets a process read its children, and here it's the other way around.
    #[cfg(target_os = "linux")]
    handler.set_ptracer(Some(helper_id));
    #[cfg(not(target_os = "linux"))]
    let _ = helper_id;
    Ok(handler)
}
