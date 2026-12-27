//! `mutants`: change the code a diff touched, one small edit at a time, and ask whether any
//! test notices.
//!
//! The other gates say whether the engine is right on what they try. This one says what they
//! do not try: an edit that alters the engine and leaves every test green is a line nothing
//! holds. `cargo-mutants` makes the edits and builds each in a copy of the tree, never here.
//!
//! It runs on GitHub alone. Each edit is a build and a test run, and an edited loop can take all
//! the memory of the machine it runs on. Whoever works on this step tries it with `--trial`: the
//! whole step over one edit, each process held to [`TRIAL_KIB`].

use std::collections::BTreeMap;
use std::path::Path;
use std::process::Command;

use crate::runner::{Outcome, cargo};
use crate::{capture, run, workspace_root};

/// The survivors somebody has read and kept, each with the reason.
const ACCEPTED: &str = "tools/mutants_accepted.tsv";

/// The crates whose code is edited: what ships, and not the gates themselves.
const PACKAGES: [&str; 2] = ["rfish", "rfish-engine"];

/// How long the tests of one mutant may run. They take seconds when they end at all.
///
/// Fixed rather than read off a first run: the tool times the changed crate's own tests, which
/// leaves out the two that run the engine, and a limit under what they need reports a mutant
/// nobody tested as one that was noticed.
const TIMEOUT_SECS: &str = "300";

/// What the test harness is told: run the engine gates too, and not the fuzz soaks.
const HARNESS: [&str; 3] = ["--include-ignored", "--skip", "soak"];

/// List the edits without colour: a lane sets `CARGO_TERM_COLOR`, and a coloured name matches
/// no line of [`ACCEPTED`].
const LIST: [&str; 4] = ["mutants", "--list", "--colors", "never"];

/// The address space one process of a `--trial` may take, in KiB.
const TRIAL_KIB: u32 = 8 << 20;

/// How many mutants bear each name.
type Tally = BTreeMap<String, usize>;

/// Cargo, with every process it starts held to `kib` of address space.
fn held(kib: u32) -> Command {
    let mut cmd = Command::new("sh");
    cmd.args(["-c", &format!("ulimit -v {kib} && exec \"$@\""), "sh", &cargo()]);
    cmd
}

/// Edit the engine code that differs from `--base`, and refuse a survivor nobody accepted.
pub(crate) fn mutants(args: &[&str]) -> Result<Outcome, String> {
    let trial = args.contains(&"--trial");
    if !trial && std::env::var_os("GITHUB_ACTIONS").is_none() {
        return Ok(Outcome::Skipped(
            "it runs on GitHub alone, where rfish_mutants.yml tries each push to main; \
             --trial tries one edit, for work on this step"
                .to_string(),
        ));
    }
    let have = Command::new(cargo()).args(["mutants", "--version"]).output();
    if !have.is_ok_and(|o| o.status.success()) {
        return Ok(Outcome::Skipped(
            "cargo-mutants is needed: cargo install --locked cargo-mutants@27.1.0".to_string(),
        ));
    }
    let value = |flag| args.iter().position(|a| *a == flag).and_then(|i| args.get(i + 1)).copied();
    let base = value("--base").unwrap_or("HEAD");
    // A build is itself parallel, so a quarter of the threads is as many as pay.
    let threads = std::thread::available_parallelism().map_or(1, usize::from);
    let jobs = value("--jobs").map_or_else(|| (threads / 4).max(1).to_string(), str::to_string);

    let root = workspace_root();
    let diff = capture(
        Command::new("git")
            .current_dir(&root)
            .args(["diff", "--no-color", "--no-ext-diff", base, "--"])
            .args(PACKAGES.map(|p| format!("crates/{p}/src"))),
    )?;
    if diff.is_empty() {
        return Ok(Outcome::Skipped(format!("no engine source differs from {base}")));
    }
    let accepted = accepted(&read(&root.join(ACCEPTED))?)?;

    // The copies are large, and `/tmp` is memory on many hosts.
    let out = root.join("target/mutants");
    let copies = out.join("tmp");
    std::fs::create_dir_all(&copies).map_err(|e| format!("{}: {e}", copies.display()))?;
    let patch = out.join("changed.diff");
    std::fs::write(&patch, diff).map_err(|e| format!("{}: {e}", patch.display()))?;

    // A diff that holds nothing to edit writes no lists, and the last run's would be read.
    let lists = out.join("mutants.out");
    if lists.exists() {
        std::fs::remove_dir_all(&lists).map_err(|e| format!("{}: {e}", lists.display()))?;
    }

    // Over a red tree every mutant fails, and would read as one that was noticed.
    let baseline = run(Command::new(cargo())
        .current_dir(&root)
        .args(["test", "--quiet", "--workspace", "--profile", "gate", "--"])
        .args(HARNESS));
    if baseline.is_err() {
        return Ok(Outcome::Fail("the tests are red before any edit".to_string()));
    }

    let (shard, jobs) = if trial {
        let edits = capture(
            Command::new(cargo())
                .current_dir(&root)
                .args(LIST)
                .args(PACKAGES.iter().flat_map(|p| ["--package", p]))
                .arg("--in-diff")
                .arg(&patch),
        )?;
        let count = edits.lines().count();
        if count == 0 {
            return Ok(Outcome::Skipped(format!("the change since {base} holds nothing to edit")));
        }
        (Some(format!("0/{count}")), "1".to_string())
    } else {
        (value("--shard").map(str::to_string), jobs)
    };

    let mut cmd = if trial { held(TRIAL_KIB) } else { Command::new(cargo()) };
    cmd.current_dir(&root)
        .env("TMPDIR", &copies)
        .env("RFISH_RESOURCES", crate::resources_dir())
        .args(["mutants", "--no-shuffle", "--baseline", "skip", "--profile", "gate"])
        .args(["--timeout", TIMEOUT_SECS, "--jobs", &jobs, "--test-workspace", "true"])
        .args(PACKAGES.iter().flat_map(|p| ["--package", p]))
        .arg("--in-diff")
        .arg(&patch)
        .arg("--output")
        .arg(&out);
    if let Some(shard) = shard {
        cmd.args(["--shard", &shard]);
    }
    let status =
        cmd.args(["--", "--"]).args(HARNESS).status().map_err(|e| format!("cargo mutants: {e}"))?;
    // 2 is a survivor and 3 a mutant that hung; both leave the lists read below.
    if !matches!(status.code(), Some(0 | 2 | 3)) {
        return Err(format!("cargo mutants exited with {status}"));
    }

    let list = |name| if lists.exists() { read(&lists.join(name)) } else { Ok(String::new()) };
    let missed = list("missed.txt")?;
    let mut tried = missed.clone();
    for name in ["caught.txt", "timeout.txt", "unviable.txt"] {
        tried.push_str(&list(name)?);
    }
    let all = capture(
        Command::new(cargo())
            .current_dir(&root)
            .args(LIST)
            .args(PACKAGES.iter().flat_map(|p| ["--package", p])),
    )?;
    let problems = judge(&accepted, &tally(&missed), &tally(&tried), &tally(&all));
    for problem in &problems {
        eprintln!("  {problem}");
    }
    println!(
        "mutants: {} tried, {} left every test green, {} accepted in {ACCEPTED}",
        tried.lines().count(),
        missed.lines().count(),
        accepted.values().sum::<usize>(),
    );
    Ok(Outcome::check(problems.is_empty(), format!("{} finding(s)", problems.len())))
}

fn read(path: &Path) -> Result<String, String> {
    std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))
}

/// Count the mutants of a `cargo mutants` list by name.
///
/// `path:line:column: edit` without the two numbers, which every change above the line moves.
fn tally(list: &str) -> Tally {
    let mut names = Tally::new();
    for line in list.lines().filter(|l| !l.is_empty()) {
        let mut parts = line.splitn(4, ':');
        let name = match (parts.next(), parts.next(), parts.next(), parts.next()) {
            (Some(path), Some(_), Some(_), Some(edit)) => format!("{path}:{edit}"),
            _ => line.to_string(),
        };
        *names.entry(name).or_default() += 1;
    }
    names
}

/// Read the accepted survivors: a name, a tab, and the reason, which is not optional.
fn accepted(text: &str) -> Result<Tally, String> {
    let mut names = Tally::new();
    for line in text.lines().filter(|l| !l.is_empty() && !l.starts_with('#')) {
        match line.split_once('\t') {
            Some((name, reason)) if !reason.trim().is_empty() => {
                *names.entry(name.to_string()).or_default() += 1;
            }
            _ => return Err(format!("{ACCEPTED}: no tab and reason after {line:?}")),
        }
    }
    Ok(names)
}

/// Compare the survivors with the accepted ones, in both directions.
///
/// One line accepts one mutant, so a second of the same name is a finding. A line goes stale
/// when the tree has no such mutant, or when all of that name were tried and fewer survived.
fn judge(accepted: &Tally, missed: &Tally, tried: &Tally, all: &Tally) -> Vec<String> {
    let of = |tally: &Tally, name: &str| tally.get(name).copied().unwrap_or(0);
    let mut problems = Vec::new();
    for (name, count) in missed {
        let kept = of(accepted, name);
        if *count > kept {
            problems.push(format!("NOTHING NOTICES  {name} ({count}, {kept} accepted)"));
        }
    }
    for (name, kept) in accepted {
        let exist = of(all, name);
        if *kept > exist {
            problems.push(format!("STALE  {name}: accepted {kept}, the tree has {exist}"));
        } else if of(tried, name) == exist && *kept > of(missed, name) {
            problems.push(format!("STALE  {name}: a test notices it now"));
        }
    }
    problems
}

#[cfg(test)]
mod tests {
    use super::*;

    const EDIT: &str = "crates/a/src/b.rs: replace + with - in f";

    #[test]
    fn a_name_outlives_a_move_of_its_line() {
        let list = "crates/a/src/b.rs:10:5: replace + with - in f\n\
                    crates/a/src/b.rs:99:7: replace + with - in f\n\
                    crates/a/src/b.rs:12:5: replace X::g -> A::B with Default::default()\n";
        let names = tally(list);
        assert_eq!(names.get(EDIT), Some(&2));
        let typed = "crates/a/src/b.rs: replace X::g -> A::B with Default::default()";
        assert_eq!(names.get(typed), Some(&1));
    }

    #[test]
    fn an_accepted_line_needs_its_reason() {
        let text = format!("# a comment\n\n{EDIT}\tequivalent: f is even\r\n");
        assert_eq!(accepted(&text).unwrap().get(EDIT), Some(&1));
        assert!(accepted(&format!("{EDIT}\n")).is_err());
        assert!(accepted(&format!("{EDIT}\t \n")).is_err());
    }

    #[test]
    fn a_survivor_and_a_stale_line_are_both_findings() {
        let some = |n: usize| if n == 0 { Tally::new() } else { Tally::from([(EDIT.into(), n)]) };
        let found = |accepted, missed, tried, all| {
            judge(&some(accepted), &some(missed), &some(tried), &some(all)).join("\n")
        };
        assert_eq!(found(0, 0, 2, 2), "", "both noticed");
        assert_eq!(found(1, 1, 2, 2), "", "the survivor is accepted");
        assert_eq!(found(1, 0, 0, 2), "", "neither was tried");
        assert_eq!(found(1, 0, 1, 2), "", "the accepted one may be the one not tried");
        assert!(found(0, 1, 1, 2).contains("NOTHING NOTICES"));
        assert!(found(1, 2, 2, 2).contains("NOTHING NOTICES"), "one line accepts one mutant");
        assert!(found(1, 0, 2, 2).contains("notices it now"));
        assert!(found(1, 0, 0, 0).contains("the tree has 0"));
    }
}
