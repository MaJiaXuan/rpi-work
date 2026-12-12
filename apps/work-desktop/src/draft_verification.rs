//! Only compare versions. Never replace a saved attachment or re-anchor a
//! comment to a different patch without the user's input.
use super::{DraftKey, Shell};
use crate::shell::project_files::{Contents, Route};
use gpui::Context;
use sha2::{Digest, Sha256};
use std::collections::HashMap;

impl Shell {
    pub(in crate::shell) fn track_reference(&self, path: &str, cx: &mut Context<Self>) {
        let key = self.draft_key();
        let Some(reference) = self.drafts.get(&key).and_then(|draft| {
            draft
                .references
                .iter()
                .find(|r| r.path == path && r.revision.is_none())
        }) else {
            return;
        };
        let (Some(node), Some(project)) = (
            &self.node,
            self.project.and_then(|i| self.snapshot.projects.get(i)),
        ) else {
            return;
        };
        let id = reference.id;
        let path = path.to_owned();
        let result = node.project_file_revision(project.id.clone(), path.clone());
        cx.spawn(async move |this, cx| {
            let Ok(Ok(revision)) = result.await else {
                return;
            };
            let _ = this.update(cx, |shell, cx| {
                if let Some(item) = shell.drafts.get_mut(&key).and_then(|d| {
                    d.references
                        .iter_mut()
                        .find(|r| r.id == id && r.path == path && r.revision.is_none())
                }) {
                    item.revision = Some(revision);
                    cx.notify();
                }
            });
        })
        .detach();
    }

    pub(super) fn verify_restored_draft(
        &self,
        key: DraftKey,
        project: String,
        cx: &mut Context<Self>,
    ) {
        let Some(draft) = self.drafts.get(&key) else {
            return;
        };
        let origins: Vec<_> = draft
            .attachments
            .iter()
            .filter_map(|a| Some((a.id, a.origin.clone()?)))
            .collect();
        let references: Vec<_> = draft
            .references
            .iter()
            .map(|r| (r.id, r.path.clone(), r.revision.clone()))
            .collect();
        let mut patches = HashMap::new();
        for item in &draft.feedback {
            if let Some(anchor) = &item.diff {
                patches
                    .entry((anchor.path.clone(), anchor.staged))
                    .or_insert_with(Vec::new)
                    .push((item.id, anchor.revision.clone()));
            }
        }
        if origins.is_empty() && references.is_empty() && patches.is_empty() {
            return;
        }
        let check = cx.background_executor().spawn(async move {
            origins
                .into_iter()
                .filter_map(|(id, origin)| (!origin.unchanged()).then_some(id))
                .collect::<Vec<_>>()
        });
        cx.spawn(async move |this, cx| {
            let changed = check.await;
            let _ = this.update(cx, |shell, cx| {
                if let Some(draft) = shell.drafts.get_mut(&key)
                    && let Some(item) = draft.attachments.iter().find(|a| changed.contains(&a.id))
                {
                    draft.attachment_notice = Some(format!(
                        "附件原文件已变化或不可用（{}），保留的是添加时的副本。",
                        item.name
                    ));
                    cx.notify();
                }
            });
            // Bound node traffic and avoid retaining a patch per comment.
            for (id, path, expected) in references {
                let request = this
                    .update(cx, |shell, _| {
                        Some(
                            shell
                                .node
                                .as_ref()?
                                .project_file_revision(project.clone(), path.clone()),
                        )
                    })
                    .ok()
                    .flatten();
                let current = match request {
                    Some(request) => request.await.ok().and_then(Result::ok),
                    None => None,
                };
                if current.is_none() || current != expected {
                    let _ = this.update(cx, |shell, cx| {
                        if let Some(draft) = shell.drafts.get_mut(&key)
                            && draft
                                .references
                                .iter()
                                .any(|r| r.id == id && r.path == path)
                        {
                            draft.attachment_notice.get_or_insert_with(|| {
                                format!("引用文件已变化或无法核对，请检查 {path}。")
                            });
                            cx.notify();
                        }
                    });
                }
            }
            for ((path, staged), items) in patches {
                let request = this
                    .update(cx, |shell, _| {
                        Some(shell.node.as_ref()?.read_project(
                            project.clone(),
                            Route::Diff {
                                path: path.clone(),
                                staged,
                            },
                        ))
                    })
                    .ok()
                    .flatten();
                let current = match request {
                    Some(request) => match request.await {
                        Ok(Ok(Contents::Diff(diff))) => {
                            Some(format!("{:x}", Sha256::digest(diff.patch.as_bytes())))
                        }
                        _ => None,
                    },
                    None => None,
                };
                let _ = this.update(cx, |shell, cx| {
                    if let Some(draft) = shell.drafts.get_mut(&key)
                        && items.iter().any(|(id, expected)| {
                            current.as_ref() != Some(expected)
                                && draft.feedback.iter().any(|f| f.id == *id)
                        })
                    {
                        draft.attachment_notice.get_or_insert_with(|| {
                            format!("差异已变化或无法核对，请检查 {path} 的行内批注。")
                        });
                        cx.notify();
                    }
                });
            }
        })
        .detach();
    }
}
