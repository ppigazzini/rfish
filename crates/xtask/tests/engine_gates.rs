//! The gates that run the engine, as one test for `cargo xtask mutants`.
//!
//! The unit suite reaches little of the search: an edit there shows in the node total or in a
//! golden. `cargo mutants` runs tests and nothing else, so the two gates are a test here, on
//! the profile the tests are built with, whose engine shares their build.

use std::process::Command;

#[test]
#[ignore = "builds the engine and needs its net; run via `cargo xtask mutants`"]
fn the_engine_gates_are_green() {
    for step in ["signature", "golden"] {
        let status = Command::new(env!("CARGO_BIN_EXE_xtask"))
            .args([step, "--profile", "gate"])
            .status()
            .expect("xtask was built for this test");
        assert!(status.success(), "`cargo xtask {step}`: {status}");
    }
}
