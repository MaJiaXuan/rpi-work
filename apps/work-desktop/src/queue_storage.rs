//! One immutable local record per follow-up. A record never grants permission to
//! replay a prompt: a crash can occur between node admission and local removal.
use super::QueuedMessage;
use crate::data::Snapshot;
use crate::shell::{attachment_storage, session_storage};
use std::{
    fs, io,
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};

pub(super) fn directory(snapshot: &Snapshot, index: usize) -> Option<PathBuf> {
    let node = session_storage::node_scope(snapshot)?;
    let session = snapshot.sessions.get(index)?;
    let root = session_storage::directory("gpui-follow-ups")?;
    Some(
        session_storage::file(&root, &node, &session.project_id, Some(&session.id))
            .with_extension(""),
    )
}

fn prefix(priority: bool) -> String {
    let time = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    if priority {
        format!("first-{:039}-", u128::MAX - time)
    } else {
        format!("later-{time:039}-")
    }
}

pub(super) fn save(dir: &Path, message: &QueuedMessage, priority: bool) -> io::Result<PathBuf> {
    attachment_storage::save(dir, &prefix(priority), &message.text, &message.attachments)
}

pub(super) fn prioritize(path: &mut PathBuf) -> io::Result<()> {
    let suffix = path.file_name().unwrap().to_string_lossy();
    let next = path.with_file_name(format!(
        "{}{}",
        prefix(true),
        suffix.splitn(3, '-').last().unwrap()
    ));
    fs::rename(&*path, &next)?;
    *path = next;
    Ok(())
}

pub(super) fn records(dir: &Path) -> io::Result<Vec<PathBuf>> {
    attachment_storage::records(dir)
}

pub(super) fn load(path: &Path) -> io::Result<QueuedMessage> {
    let (text, attachments) = attachment_storage::load(path)?;
    Ok(QueuedMessage { text, attachments })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::shell::attachments::Attachment;
    use crate::shell::message_queue::{DeferredStage, Panel};
    use rpi_extcore::prompt::PromptBlock;
    use sha2::{Digest, Sha256};
    use work_client::QueueSnapshot;
    use work_viewmodel::session_controls::SessionControls;

    fn message(text: &str) -> QueuedMessage {
        QueuedMessage {
            text: text.into(),
            attachments: vec![],
        }
    }

    #[test]
    fn isolated_by_stable_node_project_and_session() {
        let mut snapshot = Snapshot::fixture();
        assert!(directory(&snapshot, 0).is_none());
        snapshot.node_id = Some("one".into());
        let path = directory(&snapshot, 0).unwrap();
        assert_ne!(path, directory(&snapshot, 1).unwrap());
        snapshot.sessions[0].project_id = "another".into();
        assert_ne!(path, directory(&snapshot, 0).unwrap());
        snapshot.sessions[0].project_id = "rpi-work".into();
        snapshot.node_id = Some("two".into());
        assert_ne!(path, directory(&snapshot, 0).unwrap());
    }

    #[test]
    fn restore_validates_binary_payload_and_preserves_attachment_order() {
        let temp = tempfile::tempdir().unwrap();
        let binary = vec![0x55; 2 * 1024 * 1024];
        let digest = Sha256::digest(&binary);
        let mut msg = message("检查附件");
        msg.attachments.push(Attachment::inline(
            "a.txt".into(),
            PromptBlock::Text {
                text: "hello".into(),
            },
        ));
        msg.attachments.push(Attachment::inline("b.png".into(), PromptBlock::Image{mime_type:"image/png".into(),data:"iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNk+A8AAwUBAScY42YAAAAASUVORK5CYII=".into()}));
        let mut item = Attachment::inline(
            "c.bin".into(),
            PromptBlock::Text {
                text: format!("\n\n项目附件 · c.bin\n路径：rpi-attachments/{digest:x}/c.bin"),
            },
        );
        item.project_file = Some(binary.into());
        msg.attachments.push(item);
        let path = save(temp.path(), &msg, false).unwrap();
        let restored = load(&path).unwrap();
        assert_eq!(restored.text, msg.text);
        assert_eq!(restored.attachments.len(), 3);
        for (actual, expected) in restored.attachments.iter().zip(&msg.attachments) {
            assert_eq!(actual.name, expected.name);
            assert_eq!(actual.block, expected.block);
            assert_eq!(actual.project_file, expected.project_file);
        }
        let mut bytes = fs::read(&path).unwrap();
        *bytes.last_mut().unwrap() ^= 1;
        fs::write(&path, bytes).unwrap();
        assert!(load(&path).is_err());
    }

    #[test]
    fn recovered_entries_never_replay_even_after_ack_or_reordering() {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path();
        let a = save(dir, &message("one"), false).unwrap();
        let mut b = save(dir, &message("two"), false).unwrap();
        prioritize(&mut b).unwrap();
        let mut panel = Panel::default();
        panel.restore_records(1, dir);
        assert_eq!(panel.deferred[&1][0].message.text, "two");
        assert!(!panel.blocks_composer_send(1));
        let ready = SessionControls {
            send: true,
            ..Default::default()
        };
        assert!(!panel.can_dispatch(1, &ready, None));
        let id = panel.deferred[&1][0].id;
        assert!(panel.prioritize(1, id));
        assert!(panel.can_dispatch(1, &ready, None));
        panel.deferred.get_mut(&1).unwrap()[0].stage = DeferredStage::Sending;
        assert!(!panel.can_dispatch(1, &ready, None));
        // A crash during submission must not authorize a retry.
        let mut restarted = Panel::default();
        restarted.restore_records(1, dir);
        assert!(!restarted.can_dispatch(1, &ready, None));
        panel.finish_deferred(0, true);
        assert_eq!(records(dir).unwrap().len(), 2);
        panel.finish_deferred(1, false);
        assert_eq!(records(dir).unwrap().len(), 2);
        panel.deferred.get_mut(&1).unwrap()[0].stage = DeferredStage::Sending;
        panel.finish_deferred(1, true);
        assert_eq!(records(dir).unwrap(), [a]);
        assert!(!panel.can_dispatch(1, &ready, None));
        panel.take_deferred(1, 0);
        assert!(records(dir).unwrap().is_empty());
    }

    #[test]
    fn background_dispatch_respects_original_session_and_fresh_node_queue() {
        let mut panel = Panel::default();
        panel.push_deferred(
            0,
            message("later"),
            "later".into(),
            false,
            DeferredStage::Waiting,
        );
        panel.select();
        let mut controls = SessionControls {
            send: true,
            queue_read: true,
            ..Default::default()
        };
        let empty = QueueSnapshot {
            count: 0,
            items: vec![],
        };
        let busy = QueueSnapshot {
            count: 1,
            items: vec![],
        };
        assert!(!panel.can_dispatch(0, &controls, None));
        assert!(!panel.can_dispatch(0, &controls, Some(&busy)));
        assert!(!panel.can_dispatch(1, &controls, Some(&empty)));
        assert!(panel.can_dispatch(0, &controls, Some(&empty)));
        controls.resume_pending = Some(true);
        assert!(!panel.can_dispatch(0, &controls, Some(&empty)));
        controls.resume_pending = None;
        controls.send = false;
        assert!(!panel.can_dispatch(0, &controls, Some(&empty)));
        controls.send = true;
        panel.pause_deferred(0);
        assert!(!panel.can_dispatch(0, &controls, Some(&empty)));
    }
}
