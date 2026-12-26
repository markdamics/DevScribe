use std::process::Command;

#[test]
fn builds_every_page() {
    let output = Command::new(env!("CARGO_BIN_EXE_lantern")).arg(".").output().unwrap();
    assert!(output.status.success());
}
