//! Saves made in the local editor must all reach the server.

use std::sync::mpsc::channel;

use super::*;

fn session(name: &str) -> EditSession {
    let dir = std::env::temp_dir()
        .join(format!("terminus-edit-test-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let local_path = dir.join("f");
    std::fs::write(&local_path, "saved").unwrap();
    EditSession {
        id: 1,
        side: SftpSide::Right,
        remote_path: "/f".into(),
        local_path,
        // Differs from the file: the user has saved since the download.
        last_mtime: SystemTime::UNIX_EPOCH,
        last_len: 0,
        dirty: false,
        stable_polls: 0,
        failures: 0,
    }
}

/// Polls with no connection, so every upload attempt fails.
async fn poll(sessions: &mut [EditSession], times: u32) -> usize {
    let (events, received) = channel();
    for _ in 0..times {
        poll_edit_sessions(sessions, &None, &None, &events, &None).await;
    }
    received
        .try_iter()
        .filter(|e| matches!(e, SftpEvent::Failed(_)))
        .count()
}

#[tokio::test]
async fn a_failed_upload_is_retried_with_a_pause() {
    let mut sessions = [session("retry")];
    assert_eq!(poll(&mut sessions, 3).await, 1);
    assert!(sessions[0].dirty, "the save is still pending");
    assert_eq!(poll(&mut sessions, 2).await, 0, "not retried at once");
    assert_eq!(poll(&mut sessions, 4).await, 0, "reported only once");
    assert_eq!(sessions[0].failures, 2, "but retried");
}

#[test]
fn closing_keeps_a_file_with_unsent_changes() {
    let unsent = session("close-unsent");
    let path = unsent.local_path.clone();
    let mut sessions = vec![unsent];
    drop_all_edit_sessions(&mut sessions);
    assert!(path.is_file());

    let mut sent = session("close-sent");
    let meta = std::fs::metadata(&sent.local_path).unwrap();
    sent.last_mtime = meta.modified().unwrap();
    sent.last_len = meta.len();
    let path = sent.local_path.clone();
    drop_edit_sessions_for_side(&mut vec![sent], SftpSide::Right);
    assert!(!path.exists());
}
