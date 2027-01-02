#![no_main]

libfuzzer_sys::fuzz_target!(|data: &[u8]| {
    khairan_server_fuzz::archive(data);
});
