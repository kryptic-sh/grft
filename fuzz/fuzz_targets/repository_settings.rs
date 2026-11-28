#![no_main]

libfuzzer_sys::fuzz_target!(|data: &[u8]| grft_fuzz::repository_settings(data));
