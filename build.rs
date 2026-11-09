//! Captures build metadata (git revision, date, rustc, profile) for the About dialog.
use std::process::Command;

fn run(cmd: &str, args: &[&str]) -> String {
    Command::new(cmd)
        .args(args)
        .output()
        .ok()
        .filter(|o| o.status.success())
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "unknown".into())
}

fn main() {
    let dirty = Command::new("git")
        .args(["status", "--porcelain", "--untracked-files=no"])
        .output()
        .map(|o| !o.stdout.is_empty())
        .unwrap_or(false);
    println!(
        "cargo:rustc-env=SVBOARD_GIT_HASH={}",
        run("git", &["rev-parse", "--short=9", "HEAD"])
    );
    println!(
        "cargo:rustc-env=SVBOARD_GIT_BRANCH={}",
        run("git", &["rev-parse", "--abbrev-ref", "HEAD"])
    );
    println!("cargo:rustc-env=SVBOARD_GIT_DIRTY={dirty}");
    // The release tag, formal version control made visible: `git describe` says
    // `v0.2.0` for a tagged build and `v0.2.0-14-gabc1234` between tags, so a bug
    // report names the release it came from instead of only a hash.
    println!(
        "cargo:rustc-env=SVBOARD_GIT_TAG={}",
        run("git", &["describe", "--tags", "--abbrev=0"])
    );
    println!(
        "cargo:rustc-env=SVBOARD_BUILD_DATE={}",
        run("date", &["-u", "+%Y-%m-%d %H:%M UTC"])
    );
    let rustc = std::env::var("RUSTC").unwrap_or_else(|_| "rustc".into());
    println!(
        "cargo:rustc-env=SVBOARD_RUSTC={}",
        run(&rustc, &["--version"])
    );
    println!(
        "cargo:rustc-env=SVBOARD_PROFILE={}",
        std::env::var("PROFILE").unwrap_or_default()
    );
    println!(
        "cargo:rustc-env=SVBOARD_TARGET={}",
        std::env::var("TARGET").unwrap_or_default()
    );
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=../.git/HEAD");
    println!("cargo:rerun-if-changed=../.git/index");
}
