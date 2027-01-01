//! Runs the app in ways that do not open a window.

use std::process::Command;

#[test]
fn only_known_arguments_should_be_accepted() {
    for (arguments, expected) in [
        (&["--version"][..], Some(0)),
        (&["--help"][..], Some(0)),
        (&["--nonsense"][..], Some(2)),
        (&["file.txt"][..], Some(2)),
        (&["--version", "extra"][..], Some(2)),
        (&["--help", "--nonsense"][..], Some(2)),
    ] {
        let output = Command::new(env!("CARGO_BIN_EXE_ucleaner"))
            .args(arguments)
            // Without a display even a mistake cannot open a window.
            .env_remove("DISPLAY")
            .env_remove("WAYLAND_DISPLAY")
            .output()
            .expect("the app starts");
        assert_eq!(output.status.code(), expected, "{arguments:?}");
    }
}
