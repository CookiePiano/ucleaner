//! Runs the helper as a normal user, who must not get anywhere.

use std::process::Command;

fn exit_code(arguments: &[&str]) -> Option<i32> {
    Command::new(env!("CARGO_BIN_EXE_ucleaner-helper"))
        .args(arguments)
        .output()
        .expect("the helper starts")
        .status
        .code()
}

#[test]
fn wrong_arguments_should_be_refused() {
    for arguments in [&[][..], &["nonsense"], &["apt-cache", "../etc"]] {
        assert_eq!(exit_code(arguments), Some(2), "{arguments:?}");
    }
}

#[test]
fn a_normal_user_should_be_refused() {
    // Root would really clean this computer.
    if rustix::process::geteuid().is_root() {
        return;
    }
    assert_eq!(
        exit_code(&["crash-reports"]),
        Some(3),
        "only root may clean"
    );
}
