//! Program output, and what the user does between reads, as `twominal_lib::fuzz::run` takes it.

#![no_main]

use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| twominal_lib::fuzz::run(data));
