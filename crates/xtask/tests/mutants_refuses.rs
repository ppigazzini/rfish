//! `cargo xtask mutants` runs on GitHub alone, save for a trial of one edit.

use std::process::Command;

/// Run the step off GitHub and return its exit code and what it said.
///
/// The base does not exist, so a step that does not refuse stops there and edits nothing.
fn off_github(flags: &[&str]) -> (Option<i32>, String) {
    let out = Command::new(env!("CARGO_BIN_EXE_xtask"))
        .args(["mutants", "--base", "no-such-revision"])
        .args(flags)
        .env_remove("GITHUB_ACTIONS")
        .output()
        .expect("xtask was built for this test");
    (out.status.code(), String::from_utf8_lossy(&out.stderr).into_owned())
}

#[test]
fn the_mutation_check_refuses_a_developers_machine() {
    let (code, said) = off_github(&[]);
    assert_eq!(code, Some(2), "{said}");
    assert!(said.contains("it runs on GitHub alone"), "{said}");
}

/// The step itself must stay testable where it is written.
#[test]
fn a_trial_of_the_step_runs_anywhere() {
    let (_, said) = off_github(&["--trial"]);
    assert!(!said.contains("it runs on GitHub alone"), "{said}");
}
