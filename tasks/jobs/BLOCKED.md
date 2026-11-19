# PARTIAL BLOCKER: m8 calendar access request (2026-11-19)

Everything in M8 is built and checked except one function: `calendar::request_access()` (the "Connect calendar" button). It returns `AppError::Settings("asking for calendar access is not built yet (needs the block2 crate)")`, marked `// BLOCKED` in `src-tauri/src/calendar.rs`.

## Why
`EKEventStore::requestFullAccessToEventsWithCompletion:` takes an Objective-C block. Building one needs the `block2` crate as a DIRECT dependency. `objc2-event-kit` (default features, all EventKit classes and the `block2` feature are on) uses block2 internally but does not re-export it, and nothing else in the dependency tree re-exports it either (searched objc2, objc2-foundation, objc2-event-kit, objc2-core-audio sources). Cargo.toml is off limits for jobs.

## What is missing (exact)
`block2 = "0.6"` in `src-tauri/Cargo.toml` `[dependencies]`. It is already in `Cargo.lock` (pulled in by objc2-event-kit), so no new download.

Not missing: the EventKit and Foundation features. `objc2-event-kit` default features turn on `objc2-foundation/NSDate`, `NSURL`, `NSError`, `NSPredicate` for the whole build, and `fetch_events` and `authorization()` compile and use them.

## Consequence until fixed
Calendar status stays "Calendar not connected" and no events are ever read, so: mic-based prompts work (title "Snimam?"), but calendar titles on those prompts and the in-person prompt never appear. Granting access by hand in System Settings does not help: macOS lists an app under Calendars only after it has asked.

## Untested sketch for `request_access` once block2 is a dependency
```rust
use block2::RcBlock;
use objc2::runtime::Bool;
use objc2_foundation::NSError;

pub fn request_access() -> Result<(), AppError> {
    // The dialog is asynchronous: do not wait for it here. Settings re-reads the status on focus.
    let handler = RcBlock::new(|_granted: Bool, _error: *mut NSError| {});
    STORE.with(|store| {
        // SAFETY: the block lives for the call; EventKit copies it.
        unsafe { store.requestFullAccessToEventsWithCompletion(RcBlock::as_ptr(&handler)) }
    });
    Ok(())
}
```
Check the pointer type against `EKEventStoreRequestAccessCompletionHandler` in `objc2-event-kit-0.3.2/src/generated/EKEventStore.rs` before using it (it is `*mut DynBlock<dyn Fn(Bool, *mut NSError)>`). The request must run on the thread that owns the store; `connect_calendar` is a sync command, so it runs on the main thread, which then holds its own thread-local store. That is fine for asking, but the detector thread has its own store and reads the new status through the class method `authorizationStatusForEntityType:`, which is global.
