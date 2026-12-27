//! What a panic leaves in the log. Alone in its file: the hook belongs to the whole process.
#![cfg(test)]

use std::sync::Mutex;

use khairan_server::http::panic_report;

#[test]
fn a_panic_is_reported_by_its_place_and_not_its_message() {
    static SEEN: Mutex<String> = Mutex::new(String::new());
    let usual = std::panic::take_hook();
    std::panic::set_hook(Box::new(|panic| *SEEN.lock().unwrap() = panic_report(panic).to_string()));
    let caught = std::panic::catch_unwind(|| panic!("made-up meeting title"));
    std::panic::set_hook(usual);
    assert!(caught.is_err());
    let report = SEEN.lock().unwrap().clone();
    assert!(report.contains(r#""level":"error","event":"panic","file":""#) && report.contains("panic_report.rs"), "{report}");
    assert!(!report.contains("meeting"), "{report}");
}
