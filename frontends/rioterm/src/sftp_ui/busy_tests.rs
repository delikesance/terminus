//! A queued transfer stays known to the browser whatever else happens in it.

use super::*;
use std::time::Duration;

fn pump_until(session: &mut ActiveSftp, done: impl Fn(&ActiveSftp) -> bool) {
    for _ in 0..200 {
        session.pump();
        if done(session) {
            return;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    panic!("timed out: {}", session.state.status);
}

/// A browser whose transfer is waiting on "replace the file?".
fn waiting_on_conflict(name: &str) -> (ActiveSftp, PathBuf) {
    let root = std::env::temp_dir()
        .join(format!("terminus-sftp-busy-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let (left, right) = (root.join("L"), root.join("R"));
    std::fs::create_dir_all(&left).unwrap();
    std::fs::create_dir_all(&right).unwrap();
    std::fs::write(left.join("f"), "new").unwrap();
    std::fs::write(right.join("f"), "old").unwrap();
    let mut session = ActiveSftp::start_local_dual(left.clone(), right.clone(), None);
    session.worker.send(SftpCommand::Transfer {
        from_side: SftpSide::Left,
        from_path: left.join("f").to_string_lossy().into_owned(),
        to_side: SftpSide::Right,
        to_cwd: right.to_string_lossy().into_owned(),
        name: "f".into(),
    });
    pump_until(&mut session, |s| s.state.conflict.is_some());
    (session, root)
}

#[test]
fn an_unrelated_failure_keeps_the_question_on_screen() {
    let (mut session, root) = waiting_on_conflict("failed");
    session.worker.send(SftpCommand::ListLocal {
        side: SftpSide::Left,
        path: root.join("missing"),
    });
    pump_until(&mut session, |s| s.state.error.is_some());

    assert!(session.state.conflict.is_some());
    session.close();
    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn browsing_does_not_make_a_running_transfer_idle() {
    let (mut session, root) = waiting_on_conflict("browse");
    // As while copying: no question, and a listing wiped the progress line.
    session.state.conflict = None;
    session.state.clear_transfer();

    assert!(session.busy());

    session.cancel_transfer();
    pump_until(&mut session, |s| !s.busy());
    session.close();
    let _ = std::fs::remove_dir_all(root);
}

/// The worker may be busy with a slow listing when the transfer is asked for.
#[test]
fn a_transfer_counts_from_the_moment_it_is_sent() {
    let root = std::env::temp_dir()
        .join(format!("terminus-sftp-busy-sent-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(root.join("R")).unwrap();
    std::fs::write(root.join("f"), "new").unwrap();
    std::fs::write(root.join("R/f"), "old").unwrap();
    let mut session = ActiveSftp::start_local_dual(root.clone(), root.join("R"), None);

    session.worker.send(SftpCommand::Transfer {
        from_side: SftpSide::Left,
        from_path: root.join("f").to_string_lossy().into_owned(),
        to_side: SftpSide::Right,
        to_cwd: root.join("R").to_string_lossy().into_owned(),
        name: "f".into(),
    });
    assert!(session.busy());

    session.cancel_transfer();
    pump_until(&mut session, |s| !s.busy());
    pump_until(&mut session, |s| s.state.status == "Transfer cancelled");
    assert_eq!(std::fs::read_to_string(root.join("R/f")).unwrap(), "old");
    session.close();
    let _ = std::fs::remove_dir_all(root);
}
