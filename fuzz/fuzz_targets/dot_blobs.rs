#![no_main]

libfuzzer_sys::fuzz_target!(|data: &[u8]| grft_fuzz::dot_blobs(data));
