#![no_main]

libfuzzer_sys::fuzz_target!(|data: &[u8]| grft_fuzz::loose_object(data));
