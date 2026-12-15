use super::*;

#[test]
fn payload_round_trips() {
    let paths = vec![PathBuf::from("/tmp/a b.md"), PathBuf::from("/home/x/notes.md")];
    assert_eq!(decode(&encode(&paths)), paths);
    assert!(decode("").is_empty());
    assert!(decode("\n  \n").is_empty());
}

#[cfg(unix)]
fn temp_socket(tag: &str) -> PathBuf {
    std::env::temp_dir().join(format!("devscribe-notes-test-{tag}-{}.sock", std::process::id()))
}

#[cfg(unix)]
#[test]
fn hand_off_reaches_a_listening_instance() {
    let socket = temp_socket("handoff");
    let _ = std::fs::remove_file(&socket);
    let listener = bind(&socket).expect("binds a fresh socket");
    let server = std::thread::spawn(move || {
        let (stream, _) = listener.accept().unwrap();
        serve(stream)
    });
    let paths = vec![PathBuf::from("/tmp/one.md"), PathBuf::from("/tmp/two.md")];
    assert!(try_hand_off(&socket, &paths));
    assert_eq!(server.join().unwrap(), paths);
    let _ = std::fs::remove_file(&socket);
}

#[cfg(unix)]
#[test]
fn no_instance_means_no_hand_off() {
    let socket = temp_socket("none");
    let _ = std::fs::remove_file(&socket);
    assert!(!try_hand_off(&socket, &[PathBuf::from("/tmp/x.md")]));
}

#[cfg(unix)]
#[test]
fn stale_socket_file_is_replaced() {
    let socket = temp_socket("stale");
    let _ = std::fs::remove_file(&socket);
    // A bound-then-dropped listener leaves its socket file behind, with
    // nobody accepting on it — what a crashed instance leaves.
    drop(bind(&socket).unwrap());
    assert!(socket.exists());
    assert!(!try_hand_off(&socket, &[]));
    let rebound = bind(&socket);
    assert!(rebound.is_some(), "a dead socket file doesn't block the next instance");
    // ...but a live one does.
    assert!(bind(&socket).is_none());
    drop(rebound);
    let _ = std::fs::remove_file(&socket);
}
