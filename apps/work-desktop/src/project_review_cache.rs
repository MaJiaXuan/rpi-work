//! Keep the change list and patch independent of transcript and animation frames.
use super::{Diff, Route, Shell, diff_view};
use gpui::{
    AnyElement, AnyView, Context, Entity, Render, SharedString, WeakEntity, Window, div, prelude::*,
};
use std::{
    cell::{OnceCell, RefCell},
    rc::Rc,
    sync::Arc,
};

#[derive(Default)]
pub(super) struct Cache {
    view: OnceCell<Entity<Review>>,
    pub(super) patch: OnceCell<Prepared>,
}

struct Review {
    shell: WeakEntity<Shell>,
    #[cfg(all(test, feature = "ui-tests"))]
    renders: usize,
}

impl Render for Review {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        #[cfg(all(test, feature = "ui-tests"))]
        {
            self.renders += 1;
        }
        let body = self
            .shell
            .update(cx, |shell, cx| shell.review_scroll(cx))
            .ok();
        div().size_full().flex().flex_col().children(body)
    }
}

impl Shell {
    pub(super) fn cached_review_scroll(&self, cx: &mut Context<Self>) -> AnyElement {
        // The source editor owns its own input, focus and loading updates.
        if matches!(self.files.route, Some(Route::Source(_))) {
            return self.review_scroll(cx);
        }
        let view = self.files.review_cache.view.get_or_init(|| {
            let owner = cx.entity();
            cx.new(|cx| {
                cx.observe(&owner, |_, _, cx| cx.notify()).detach();
                Review {
                    shell: owner.downgrade(),
                    #[cfg(all(test, feature = "ui-tests"))]
                    renders: 0,
                }
            })
        });
        let mut style = div().flex_1().min_h_0().min_w_0();
        AnyView::from(view.clone())
            .cached(std::mem::take(style.style()))
            .into_any_element()
    }
}

pub(super) struct Row {
    pub(super) index: usize,
    pub(super) kind: &'static str,
    pub(super) body: SharedString,
    pub(super) old_number: Option<u32>,
    pub(super) new_number: Option<u32>,
}

pub(super) struct Prepared {
    pub(super) layout: Rc<RefCell<Option<Rc<Geometry>>>>,
    pub(super) original: Arc<Diff>,
    pub(super) rows: Vec<Row>,
    pub(super) hunks: Rc<[usize]>,
    pub(super) structured: bool,
    pub(super) gutter_digits: usize,
    pub(super) feedback_revision: Option<String>,
}

impl Prepared {
    pub(super) fn new(diff: &Arc<Diff>) -> Self {
        let view = diff_view::present(&diff.patch, &diff.path);
        let mut rows = Vec::with_capacity(view.rows.len());
        let mut hunks = Vec::new();
        for (index, row) in view.rows.into_iter().enumerate() {
            if view.structured && row.line.kind == "meta" {
                continue;
            }
            if row.line.kind == "hunk" {
                hunks.push(rows.len());
            }
            rows.push(Row {
                // Feedback is anchored to the original patch, including hidden headers.
                index,
                kind: row.line.kind,
                body: row
                    .line
                    .tokens
                    .iter()
                    .map(|token| token.text)
                    .collect::<String>()
                    .into(),
                old_number: row.old_number,
                new_number: row.new_number,
            });
        }
        Self {
            layout: Default::default(),
            original: Arc::clone(diff),
            rows,
            hunks: hunks.into(),
            structured: view.structured,
            gutter_digits: view.gutter_digits,
            feedback_revision: view.feedback_revision,
        }
    }
}

// Measure the native, non-wrapping rows once. In particular the widest row
// may be off screen, and hunk headers have a different height from code.
pub(super) struct Geometry {
    viewport: gpui::Pixels,
    pub(super) width: gpui::Pixels,
    tops: Vec<gpui::Pixels>,
    comments: Rc<[(usize, String)]>,
}

impl Geometry {
    pub(super) fn measure(
        viewport: gpui::Pixels,
        bounds: &[gpui::Bounds<gpui::Pixels>],
        comments: Rc<[(usize, String)]>,
    ) -> Option<Self> {
        let origin = bounds.first()?.top();
        let mut tops: Vec<_> = bounds.iter().map(|row| row.top() - origin).collect();
        tops.push(bounds.last()?.bottom() - origin);
        Some(Self {
            viewport,
            width: bounds.iter().map(|row| row.size.width).max()?,
            tops,
            comments,
        })
    }

    pub(super) fn visible(&self, top: gpui::Pixels) -> std::ops::Range<usize> {
        // Keep some overscan on either side for wheel and trackpad scrolling.
        let first = self
            .tops
            .partition_point(|&y| y < top - gpui::px(120.))
            .saturating_sub(1);
        let end = self
            .tops
            .partition_point(|&y| y < top + super::DIFF_HEIGHT + gpui::px(120.));
        first..end.min(self.tops.len() - 1)
    }

    pub(super) fn height(&self, range: std::ops::Range<usize>) -> gpui::Pixels {
        self.tops[range.end] - self.tops[range.start]
    }
}

impl Prepared {
    pub(super) fn geometry(
        &self,
        width: gpui::Pixels,
        comments: &[(usize, &str)],
    ) -> Option<Rc<Geometry>> {
        self.layout
            .borrow()
            .as_ref()
            .filter(|g| {
                g.viewport == width
                    && g.comments
                        .iter()
                        .map(|(index, text)| (*index, text.as_str()))
                        .eq(comments.iter().copied())
            })
            .cloned()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn patch() -> Diff {
        Diff {
            path: "x".into(),
            staged: Some(false),
            patch: format!(
                "--- a/x\n+++ b/x\n@@ -1,100 +1,100 @@\n{} {}\n{}@@ -200 +200 @@\n-old\n+new\n",
                " same\n".repeat(60),
                "w".repeat(200),
                " same\n".repeat(39),
            ),
        }
    }

    #[test]
    fn feedback_uses_original_patch_indices_after_filtering_headers() {
        let source = Arc::new(patch());
        let view = Prepared::new(&source);
        assert!(Arc::ptr_eq(&view.original, &source));
        assert!(view.structured);
        assert_eq!(&*view.hunks, &[0, 101]);
        let row = view.rows.last().unwrap();
        assert_eq!(row.new_number, Some(200));
        let source = &view.original.patch;
        let draft =
            diff_view::feedback_draft(source, source, "x", false, row.index, "check").unwrap();
        assert_eq!(draft.revision, view.feedback_revision.unwrap());
        assert!(draft.message.contains("+new"));
    }

    #[cfg(feature = "ui-tests")]
    #[gpui::test]
    fn review_reuses_layout_and_keeps_patch_scroll_extents(cx: &mut gpui::TestAppContext) {
        use super::super::{Contents, Tab};
        use gpui::{point, px, size};
        cx.update(|cx| {
            gpui_component::init(cx);
            crate::updates::Updates::initialize(vec![], cx);
        });
        let (root, cx) = cx.add_window_view(|window, cx| {
            let view = cx.new(|cx| {
                let mut shell = Shell::new(
                    crate::data::Snapshot::fixture(),
                    None,
                    window.appearance(),
                    cx,
                );
                shell.runtime = Default::default();
                shell.files.tab = Tab::Changes;
                shell.files.changes = Some(work_client::GitStatus {
                    is_repository: true,
                    branch: None,
                    repository_root: None,
                    worktree_path: None,
                    files: vec![work_core::api::ChangedFile {
                        path: "x".into(),
                        original_path: None,
                        status: " M".into(),
                        staged: false,
                        unstaged: true,
                    }],
                });
                shell.files.route = Some(Route::Diff {
                    path: "x".into(),
                    staged: false,
                });
                shell.files.result = Some(Ok(Contents::Diff(Arc::new(patch()))));
                shell.reveal_inspector(window);
                shell
            });
            crate::Workbench::root(view, window, cx)
        });
        cx.simulate_resize(size(px(1600.), px(950.)));
        cx.run_until_parked();
        let shell = cx.update(|_, cx| {
            crate::Workbench::from_root(root.read(cx))
                .unwrap()
                .read(cx)
                .active()
        });
        let (review, scroll, offsets, original) = cx.update(|_, cx| {
            let files = &shell.read(cx).files;
            let cache = &files.review_cache;
            (
                cache.view.get().unwrap().clone(),
                files.diff_scroll.clone(),
                files.diff_hunk_offsets.clone(),
                cache.patch.get().unwrap().original.clone(),
            )
        });
        let initial = cx.update(|_, cx| review.read(cx).renders);
        let extent = scroll.max_offset();
        assert!(
            extent.width > px(0.) && extent.height > px(1000.),
            "{extent:?}"
        );
        assert_eq!(offsets.borrow().len(), 2);
        let hunk = offsets.borrow()[1];
        assert!(hunk > extent.height);
        for _ in 0..3 {
            cx.update(|_, cx| {
                let transcript = shell.read(cx).transcript.view.entity_id();
                gpui::App::notify(cx, transcript);
            });
            cx.run_until_parked();
        }
        cx.update(|_, cx| assert_eq!(review.read(cx).renders, initial));
        let position = scroll.bounds().center();
        cx.simulate_mouse_move(position, None, Default::default());
        cx.simulate_event(gpui::ScrollWheelEvent {
            position,
            delta: gpui::ScrollDelta::Pixels(point(px(0.), px(-180.))),
            ..Default::default()
        });
        cx.run_until_parked();
        assert!(scroll.offset().y < px(0.));
        scroll.set_offset(point(px(-20.), -extent.height));
        cx.update(|_, cx| shell.update(cx, |_, cx| cx.notify()));
        cx.run_until_parked();
        cx.update(|_, cx| {
            assert!(review.read(cx).renders > initial);
            let prepared = shell.read(cx).files.review_cache.patch.get().unwrap();
            assert!(Arc::ptr_eq(&prepared.original, &original));
            let geometry = prepared.geometry(scroll.bounds().size.width, &[]).unwrap();
            let visible = geometry.visible(-scroll.offset().y);
            assert!(visible.contains(&101) && visible.len() < 35, "{visible:?}");
            assert_eq!(scroll.max_offset(), extent);
            assert_eq!(offsets.borrow()[1], hunk);
        });
        // Re-enable line feedback while scrolled to the bottom. The offscreen
        // keyboard targets must preserve the same geometry as the spacers.
        cx.update(|_, cx| {
            shell.update(cx, |shell, cx| {
                let session_id = shell.snapshot.sessions[shell.session.unwrap()].id.clone();
                shell.runtime.frame = Some(crate::data::SessionFrame {
                    projection: work_core::RunProjection::new(&session_id),
                    session_id,
                    history: Default::default(),
                    message_page: Default::default(),
                    settlement: None,
                    access: None,
                    dialogs: vec![],
                    pending_resume: false,
                    event: "ready".into(),
                    tool_call_id: None,
                    thinking_boundary: None,
                    compaction_active: None,
                    observed_at: std::time::Instant::now(),
                });
                cx.notify();
            })
        });
        cx.run_until_parked();
        assert_eq!(scroll.max_offset(), extent);
        // A wrapped comment above the viewport moves the second hunk. Verify
        // both the measured frame and the subsequent clipped frame.
        let comment = "long feedback ".repeat(30).trim_end().to_owned();
        let source = &original.patch;
        let draft = diff_view::feedback_draft(source, source, "x", false, 3, &comment).unwrap();
        cx.update(|_, cx| {
            shell.update(cx, |shell, cx| {
                assert!(shell.drafts.edit(shell.draft_key()).add_feedback(draft));
                cx.notify();
            })
        });
        cx.run_until_parked();
        let annotated = scroll.max_offset();
        assert!(annotated.height > extent.height);
        let annotated_hunk = offsets.borrow()[1];
        assert!(annotated_hunk > hunk);
        let measured = cx.update(|_, cx| {
            let prepared = shell.read(cx).files.review_cache.patch.get().unwrap();
            let width = scroll.bounds().size.width;
            assert!(prepared.geometry(width, &[]).is_none());
            assert!(prepared.geometry(width, &[(3, "edited")]).is_none());
            prepared.geometry(width, &[(3, &comment)]).unwrap()
        });
        scroll.set_offset(point(px(0.), -annotated.height));
        cx.update(|_, cx| shell.update(cx, |_, cx| cx.notify()));
        cx.run_until_parked();
        assert_eq!(scroll.max_offset(), annotated);
        assert_eq!(offsets.borrow()[1], annotated_hunk);
        cx.update(|_, cx| {
            let prepared = shell.read(cx).files.review_cache.patch.get().unwrap();
            assert!(Rc::ptr_eq(
                &measured,
                &prepared
                    .geometry(scroll.bounds().size.width, &[(3, &comment)])
                    .unwrap()
            ));
        });
        cx.update(|_, cx| {
            shell.update(cx, |shell, cx| {
                shell.drafts.edit(shell.draft_key()).feedback.clear();
                cx.notify();
            })
        });
        cx.run_until_parked();
        assert_eq!(offsets.borrow()[1], hunk);
        assert_eq!(scroll.max_offset(), extent);
        let button = scroll.bounds().bottom_right() - point(px(11.), px(11.));
        cx.simulate_mouse_move(button, None, Default::default());
        cx.simulate_mouse_down(button, gpui::MouseButton::Left, Default::default());
        cx.simulate_mouse_up(button, gpui::MouseButton::Left, Default::default());
        cx.run_until_parked();
        cx.update(|_, cx| assert!(shell.read(cx).comment.is_some()));
    }
}
