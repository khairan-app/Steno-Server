#![no_main]

libfuzzer_sys::fuzz_target!(init: khairan_server_fuzz::before_archive(), |data: &[u8]| {
    khairan_server_fuzz::archive(data);
});
