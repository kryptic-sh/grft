#![no_main]

libfuzzer_sys::fuzz_target!(|data: &[u8]| grft_fuzz::object_id_hex(data));
