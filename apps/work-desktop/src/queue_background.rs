//! Observe only sessions with waiting local work. Never swap the foreground
//! session, its queue snapshot, composer settings, or transcript to do this.
use super::Shell;
use gpui::Context;
use std::{collections::HashSet, time::Duration};
use tokio::task::AbortHandle;
use work_core::{ConnectionState, RunPhase};

struct Watch(AbortHandle);
impl Drop for Watch {
    fn drop(&mut self) {
        self.0.abort();
    }
}

impl Shell {
    fn background_queue(&self, index: usize) -> bool {
        self.session != Some(index)
            && self
                .snapshot
                .sessions
                .get(index)
                .is_some_and(|session| session.visible())
            && self.queue.waiting(index).is_some()
    }

    pub(in crate::shell) fn sync_queue_workers(&mut self, cx: &mut Context<Self>) {
        if self.queue.deferred.is_empty() {
            self.queue.workers.clear();
            return;
        }
        let Some(node) = &self.node else { return };
        let needed: HashSet<_> = self
            .queue
            .deferred
            .keys()
            .copied()
            .filter(|&i| self.background_queue(i))
            .collect();
        self.queue.workers.retain(|index, _| needed.contains(index));
        for index in needed {
            if self.queue.workers.contains_key(&index) {
                continue;
            }
            let id = self.snapshot.sessions[index].id.clone();
            let (mut updates, abort) = node.watch(id.clone());
            let watch = Watch(abort);
            let executor = cx.background_executor().clone();
            let task = cx.spawn(async move |this, cx| {
                let _watch = watch;
                while let Some(Ok(frame)) = updates.recv().await {
                    if frame.session_id != id {
                        break;
                    }
                    let online = frame.projection.connection == ConnectionState::Online;
                    if !online {
                        continue;
                    }
                    if !this
                        .update(cx, |shell, cx| {
                            if !shell.background_queue(index) {
                                return false;
                            }
                            shell.runtime.turn_timings.observe(index, &frame);
                            shell.queue.observe_session(index, &frame);
                            shell.observe_requests(index, &frame, cx);
                            if shell.queue.waiting(index).is_none() {
                                cx.notify();
                            }
                            true
                        })
                        .unwrap_or(false)
                    {
                        return;
                    }
                    if !matches!(
                        frame.projection.phase,
                        RunPhase::Ready | RunPhase::Settled(_)
                    ) || frame.access.is_none()
                        || !frame.dialogs.is_empty()
                    {
                        continue;
                    }
                    // A previous ACK, a config write or a queue read can finish without
                    // another run event. Recheck only while the last observation is idle.
                    while updates.is_empty() && !updates.is_closed() {
                        let Ok(Some((config, queue))) = this.update(cx, |shell, _| {
                            if !shell.background_queue(index) {
                                return None;
                            }
                            let node = shell.node.as_ref()?;
                            let controls = shell.controls_for(Some(index), Some(&frame), None);
                            let pending = shell.pending_for(Some(index));
                            let config = (shell.composer.config.has_pending_choices(Some(index))
                                && controls.online
                                && !controls.busy
                                && !pending.configuring
                                && !pending.uncertain)
                                .then(|| node.observe_config(id.clone()));
                            let queue = (controls.send
                                && controls.queue_read
                                && (controls.resume_pending.is_none()
                                    || shell.queue.skipped_resume.contains(&index))
                                && !shell.queue.waiting(index)?.priority)
                                .then(|| node.read_queue(id.clone()));
                            Some((config, queue))
                        }) else {
                            return;
                        };
                        let observed = match config {
                            Some(read) => read.await.ok().and_then(Result::ok),
                            None => None,
                        };
                        let snapshot = match queue {
                            Some(read) => read.await.ok().and_then(Result::ok),
                            None => None,
                        };
                        if !updates.is_empty() || updates.is_closed() {
                            break;
                        }
                        let done = this
                            .update(cx, |shell, cx| {
                                if !shell.background_queue(index)
                                    || shell.snapshot.sessions[index].id != id
                                {
                                    return true;
                                }
                                let controls = shell.controls_for(
                                    Some(index),
                                    Some(&frame),
                                    observed.as_ref(),
                                );
                                if shell.composer.config.has_pending_choices(Some(index)) {
                                    if let Some(observed) = observed {
                                        shell.apply_config_for(index, &observed, &controls, cx);
                                    }
                                    return false;
                                }
                                if !shell
                                    .queue
                                    .can_dispatch(index, &controls, snapshot.as_ref())
                                {
                                    return false;
                                }
                                let attachments = frame.access.as_ref().is_some_and(|a| {
                                    a.supports_prompt_content() && a.supports_command("prompt")
                                });
                                shell.dispatch_deferred(
                                    index,
                                    attachments,
                                    frame.projection.cursor,
                                    frame.settlement.clone(),
                                    cx,
                                );
                                true
                            })
                            .unwrap_or(true);
                        if done {
                            return;
                        }
                        executor.timer(Duration::from_secs(1)).await;
                    }
                }
                let _ = this.update(cx, |shell, cx| {
                    if shell.background_queue(index) {
                        shell.queue.pause_deferred(index);
                        shell
                            .queue
                            .notices
                            .insert(index, "后台连接已断开，已暂停本机后续消息。".into());
                        cx.notify();
                    }
                });
            });
            self.queue.workers.insert(index, task);
        }
    }
}
