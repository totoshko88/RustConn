//! The success path of `observe`, run on the process's main thread.
//!
//! libtest runs every test on a thread of its own, where `observe` answers
//! `OffMainThread`, so the unit tests cannot reach a real registration. This
//! target is `harness = false`: its `main` is the process's main thread, the
//! one `MainThreadMarker` accepts.
//!
//! It posts `NSWorkspaceWillSleepNotification` on `NSWorkspace`'s own
//! notification centre, which is local to this process: nothing else sees the
//! post and nothing is put to sleep. The workspace centre delivers on the
//! posting thread before the post returns, so no run loop is needed.
//! `com.apple.screenIsLocked` is not posted: it goes through the distributed
//! centre, which every process of the session listens to.
//!
//! A panic fails the target; reaching the end of `main` passes it. Off macOS
//! `main` does nothing, since `observe` answers `Unsupported` there and the
//! unit tests cover that.
#![cfg_attr(
    target_os = "macos",
    expect(
        unsafe_code,
        reason = "reads AppKit's notification-name static and posts to a notification centre, \
                  both `unsafe` in objc2"
    )
)]

#[cfg(target_os = "macos")]
fn main() {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    use objc2_app_kit::{NSWorkspace, NSWorkspaceWillSleepNotification};
    use rustconn_lock_sys::{LockSignal, ObserveOutcome, observe};

    let sleeps = Arc::new(AtomicUsize::new(0));
    let locks = Arc::new(AtomicUsize::new(0));
    let outcome = {
        let sleeps = Arc::clone(&sleeps);
        let locks = Arc::clone(&locks);
        observe(move |signal| {
            let counter = match signal {
                LockSignal::WillSleep => &sleeps,
                LockSignal::ScreenLocked => &locks,
            };
            counter.fetch_add(1, Ordering::SeqCst);
        })
    };
    let observers = match outcome {
        ObserveOutcome::Observing(observers) => observers,
        other => panic!(
            "observe on the main thread must register: {}",
            other.describe()
        ),
    };

    let centre = NSWorkspace::sharedWorkspace().notificationCenter();
    // SAFETY: reading an `extern` static AppKit exports as an immutable
    // `NSString *` constant, bound by dyld before `main` runs because this
    // binary links AppKit.
    let will_sleep = unsafe { NSWorkspaceWillSleepNotification };
    let post = || {
        // SAFETY: the name is AppKit's constant and the sender is `nil`,
        // which `postNotificationName:object:` accepts.
        unsafe { centre.postNotificationName_object(will_sleep, None) };
    };

    post();
    assert_eq!(
        sleeps.load(Ordering::SeqCst),
        1,
        "a will-sleep post reaches the handler once"
    );
    assert_eq!(
        locks.load(Ordering::SeqCst),
        0,
        "a will-sleep post is not a lock"
    );

    drop(observers);
    post();
    assert_eq!(
        sleeps.load(Ordering::SeqCst),
        1,
        "after the guard is dropped the handler is never called again"
    );
}

#[cfg(not(target_os = "macos"))]
fn main() {}
