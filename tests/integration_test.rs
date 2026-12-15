// SPDX-License-Identifier: GPL-3.0-or-later
//! Integration tests for sigmaos-daemon-apt (AAA pattern).

use sigmaos_daemon_apt::{AptDaemon, DaemonError, DaemonState, OpType, PackageOp};
use std::path::PathBuf;

fn tmp_path(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("sigmaos-daemon-apt-test-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    dir.join(name)
}

#[test]
fn uid_gate_boundaries() {
    // Arrange
    let mut daemon = AptDaemon::new();

    // Act & Assert: root and regular users pass, system uids 1-999 denied
    assert!(daemon
        .submit_request(0, OpType::Install, vec!["a".into()])
        .is_ok());
    let mut daemon = AptDaemon::new();
    assert!(daemon
        .submit_request(999, OpType::Install, vec!["a".into()])
        .is_err());
    let mut daemon = AptDaemon::new();
    assert!(daemon
        .submit_request(1000, OpType::Install, vec!["a".into()])
        .is_ok());
}

#[test]
fn system_uid_denial_names_the_uid() {
    // Arrange
    let mut daemon = AptDaemon::new();

    // Act
    let err = daemon
        .submit_request(42, OpType::Purge, vec!["x".into()])
        .unwrap_err();

    // Assert
    assert_eq!(err, DaemonError::PermissionDenied("UID 42".into()));
}

#[test]
fn op_ids_increment_across_submissions() {
    // Arrange
    let mut daemon = AptDaemon::new();

    // Act
    let id1 = daemon
        .submit_request(1000, OpType::Install, vec!["a".into()])
        .unwrap();
    let id2 = daemon
        .submit_request(1000, OpType::Remove, vec!["b".into()])
        .unwrap();
    let id3 = daemon
        .submit_request(0, OpType::Upgrade, vec!["c".into()])
        .unwrap();

    // Assert
    assert_eq!((id1, id2, id3), (1, 2, 3));
}

#[test]
fn package_op_rejects_empty_and_unsafe_names() {
    // Arrange & Act & Assert
    assert!(PackageOp::new(1, OpType::Install, vec![], 1000).is_err());
    assert!(PackageOp::new(1, OpType::Install, vec!["has space".into()], 1000).is_err());
    assert!(PackageOp::new(1, OpType::Install, vec!["a/b".into()], 1000).is_err());
    assert!(PackageOp::new(1, OpType::Install, vec!["".into()], 1000).is_err());
    assert!(PackageOp::new(1, OpType::Install, vec!["valid-pkg_1.0+dfsg".into()], 1000).is_ok());
}

#[test]
fn pending_returns_fifo_snapshot() {
    // Arrange
    let mut daemon = AptDaemon::new();
    daemon
        .submit_request(1000, OpType::Install, vec!["first".into()])
        .unwrap();
    daemon
        .submit_request(1000, OpType::Remove, vec!["second".into()])
        .unwrap();

    // Act
    let pending = daemon.pending();

    // Assert
    assert_eq!(pending.len(), 2);
    assert_eq!(pending[0].packages, vec!["first"]);
    assert_eq!(pending[1].packages, vec!["second"]);
    assert_eq!(pending[0].op_type, OpType::Install);
    assert_eq!(pending[1].op_type, OpType::Remove);
}

#[test]
fn process_next_drains_queue_in_order() {
    // Arrange
    let mut daemon = AptDaemon::new();
    let id1 = daemon
        .submit_request(1000, OpType::Install, vec!["a".into()])
        .unwrap();
    let id2 = daemon
        .submit_request(1000, OpType::Remove, vec!["b".into()])
        .unwrap();

    // Act
    let first = daemon.process_next().unwrap();
    let second = daemon.process_next().unwrap();
    let third = daemon.process_next().unwrap();

    // Assert
    assert_eq!(first, Some(id1));
    assert_eq!(second, Some(id2));
    assert_eq!(third, None);
    assert_eq!(daemon.state(), DaemonState::Completed);
}

#[test]
fn save_file_contains_next_id_header_and_op_lines() {
    // Arrange
    let mut daemon = AptDaemon::new();
    daemon
        .submit_request(1000, OpType::Install, vec!["vim".into(), "nano".into()])
        .unwrap();
    let path = tmp_path("queue.txt");

    // Act
    daemon.save_to(&path).unwrap();
    let text = std::fs::read_to_string(&path).unwrap();

    // Assert
    assert!(text.starts_with("next-id 2\n"));
    assert!(text.contains("op 1 1000 install vim,nano"));
}

#[test]
fn load_preserves_next_id_for_future_submissions() {
    // Arrange
    let mut daemon = AptDaemon::new();
    daemon
        .submit_request(1000, OpType::Install, vec!["a".into()])
        .unwrap();
    daemon
        .submit_request(1000, OpType::Install, vec!["b".into()])
        .unwrap();
    let path = tmp_path("queue2.txt");
    daemon.save_to(&path).unwrap();

    // Act: consume one op, save, reload, submit again
    daemon.process_next().unwrap();
    daemon.save_to(&path).unwrap();
    let mut loaded = AptDaemon::load_from(&path).unwrap();
    let new_id = loaded
        .submit_request(1000, OpType::Purge, vec!["c".into()])
        .unwrap();

    // Assert: next_id was 3 after two submits; reload keeps it monotonic
    assert_eq!(new_id, 3);
}

#[test]
fn load_from_missing_file_yields_empty_daemon() {
    // Arrange
    let path = tmp_path("no-such-queue.txt");
    let _ = std::fs::remove_file(&path);

    // Act
    let daemon = AptDaemon::load_from(&path).unwrap();

    // Assert
    assert_eq!(daemon.queue_len(), 0);
    assert_eq!(daemon.state(), DaemonState::Idle);
}

#[test]
fn corrupt_op_type_line_is_rejected() {
    // Arrange
    let path = tmp_path("bad-queue.txt");
    std::fs::write(&path, "next-id 1\nop 1 1000 teleport pkg\n").unwrap();

    // Act
    let err = AptDaemon::load_from(&path).unwrap_err();

    // Assert
    assert_eq!(err, DaemonError::CorruptLine(2));
}
