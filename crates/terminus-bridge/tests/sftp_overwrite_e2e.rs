//! Copying a folder onto an existing one asks before replacing anything.

#[allow(dead_code, unused_imports)]
mod sftp_e2e_support;

use std::path::PathBuf;
use std::time::{Duration, Instant};

use sftp_e2e_support::SessionDriver;
use terminus_bridge::{ConflictAction, SftpCommand, SftpEvent, SftpSide};

fn tree(name: &str) -> PathBuf {
    let root = std::env::temp_dir()
        .join(format!("terminus-overwrite-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(root.join("src/proj")).unwrap();
    std::fs::create_dir_all(root.join("dst/proj")).unwrap();
    std::fs::write(root.join("src/proj/a"), "new").unwrap();
    std::fs::write(root.join("dst/proj/a"), "old").unwrap();
    std::fs::write(root.join("dst/proj/extra"), "mine").unwrap();
    root
}

/// Copy `src/proj` into `dst`, answer the conflict, wait for the job to end.
fn copy(root: &std::path::Path, answer: ConflictAction) {
    let driver = SessionDriver::local_dual(root.join("src"), root.join("dst"));
    std::thread::sleep(Duration::from_millis(200));
    driver.worker.drain();
    driver.worker.send(SftpCommand::TransferFolder {
        from_side: SftpSide::Left,
        from_path: root.join("src/proj").to_string_lossy().into_owned(),
        to_side: SftpSide::Right,
        to_cwd: root.join("dst").to_string_lossy().into_owned(),
        name: "proj".into(),
    });
    let deadline = Instant::now() + Duration::from_secs(10);
    let mut asked = false;
    loop {
        for event in driver.worker.drain() {
            match event {
                SftpEvent::Conflict { id, .. } => {
                    asked = true;
                    assert_eq!(
                        std::fs::read_to_string(root.join("dst/proj/a")).unwrap(),
                        "old"
                    );
                    driver.worker.send(SftpCommand::ResolveConflict {
                        id,
                        action: answer,
                        apply_to_all: false,
                    });
                }
                SftpEvent::Failed(err) => panic!("{err}"),
                // The destination pane is listed again once the job ends.
                SftpEvent::Listed {
                    side: SftpSide::Right,
                    ..
                } => {
                    assert!(asked, "copied without asking");
                    return;
                }
                _ => {}
            }
        }
        assert!(Instant::now() < deadline, "asked: {asked}");
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[test]
fn skipping_leaves_the_existing_folder_alone() {
    let root = tree("skip");
    copy(&root, ConflictAction::Keep);
    assert_eq!(
        std::fs::read_to_string(root.join("dst/proj/a")).unwrap(),
        "old"
    );
}

#[test]
fn overwriting_replaces_same_names_and_keeps_the_rest() {
    let root = tree("overwrite");
    copy(&root, ConflictAction::Overwrite);
    let read = |p: &str| std::fs::read_to_string(root.join(p)).unwrap();
    assert_eq!(read("dst/proj/a"), "new");
    assert_eq!(read("dst/proj/extra"), "mine");
}

#[test]
fn a_file_in_the_way_is_an_error_not_a_folder_question() {
    let root = tree("file-in-the-way");
    std::fs::remove_dir_all(root.join("dst/proj")).unwrap();
    std::fs::write(root.join("dst/proj"), "a file").unwrap();
    let driver = SessionDriver::local_dual(root.join("src"), root.join("dst"));
    driver.worker.send(SftpCommand::TransferFolder {
        from_side: SftpSide::Left,
        from_path: root.join("src/proj").to_string_lossy().into_owned(),
        to_side: SftpSide::Right,
        to_cwd: root.join("dst").to_string_lossy().into_owned(),
        name: "proj".into(),
    });
    let event = sftp_e2e_support::wait_event(&driver.worker, |e| {
        matches!(e, SftpEvent::Conflict { .. } | SftpEvent::Failed(_))
    });
    assert!(matches!(event, SftpEvent::Failed(_)), "{event:?}");
    assert_eq!(
        std::fs::read_to_string(root.join("dst/proj")).unwrap(),
        "a file"
    );
}
