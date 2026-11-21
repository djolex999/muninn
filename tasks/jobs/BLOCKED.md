# RESOLVED: m8 calendar access request (2026-11-21)

`calendar::request_access()` now calls `EKEventStore::requestFullAccessToEventsWithCompletion:` with an empty `block2::RcBlock` completion handler (block2 0.6.2 is a direct dependency); it does not wait for the dialog.
Settings re-reads the status through the global `authorizationStatusForEntityType:` on window focus; `NSCalendarsFullAccessUsageDescription` was already in `src-tauri/Info.plist`. The permission dialog itself has NOT been exercised (needs the user, in the signed app).
