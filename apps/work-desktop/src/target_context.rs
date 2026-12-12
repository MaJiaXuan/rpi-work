//! Keep the target of an action explicit even when it differs from the open conversation.
use gpui::{Div, FontWeight, Stateful, div, prelude::*, px};

use super::Shell;
use crate::data::Snapshot;

fn conversation_project(
    snapshot: &Snapshot,
    session: Option<usize>,
    project: Option<usize>,
) -> Option<&str> {
    match session {
        Some(index) => {
            Some(snapshot.sessions.get(index)?.project_id.as_str()).filter(|id| !id.is_empty())
        }
        None => Some(&snapshot.projects.get(project?)?.id),
    }
}

// Leave space for the title before allocating any of the row to its ancestors.
fn visible_ancestors(available: f32, count: usize) -> (usize, f32) {
    let budget = (available - 160.).min(available * 0.48).clamp(0., 360.);
    let visible = count.min((budget / 80.) as usize).min(2);
    (visible, budget / visible.max(1) as f32)
}

fn project_name<'a>(snapshot: &'a Snapshot, id: &'a str) -> &'a str {
    snapshot
        .projects
        .iter()
        .find(|p| p.id == id && !p.name.is_empty())
        .map_or(id, |project| project.name.as_str())
}

impl Shell {
    pub(super) fn project_target_label(&self, id: &str) -> String {
        format!(
            "{} / {}",
            self.navigation_node_label(),
            project_name(&self.snapshot, id)
        )
    }

    pub(super) fn confirmation_target(&self, project_id: &str) -> Div {
        div()
            .flex()
            .flex_col()
            .gap_2()
            .w_full()
            .child(self.confirmation_field(
                "confirmation-node",
                self.tr("节点", "Node"),
                self.navigation_node_label(),
            ))
            .when(!project_id.is_empty(), |fields| {
                fields.child(self.confirmation_field(
                    "confirmation-project",
                    self.tr("项目", "Project"),
                    project_name(&self.snapshot, project_id).to_owned(),
                ))
            })
    }

    pub(super) fn confirmation_field(
        &self,
        id: &'static str,
        label: &'static str,
        value: String,
    ) -> Div {
        div()
            .w_full()
            .flex()
            .items_center()
            .gap_3()
            .child(
                self.text(label, 13., self.palette.muted)
                    .w(px(56.))
                    .flex_none(),
            )
            .child(
                self.navigation_tooltip(
                    self.text(value.clone(), 14., self.palette.text)
                        .id(id)
                        .flex_1()
                        .min_w_0()
                        .truncate(),
                    value,
                ),
            )
    }

    pub(super) fn conversation_target_label(&self) -> String {
        match conversation_project(&self.snapshot, self.session, self.project) {
            Some(id) => self.project_target_label(id),
            None => format!(
                "{} / {}",
                self.navigation_node_label(),
                self.tr("未分配项目", "No project")
            ),
        }
    }

    pub(super) fn target_caption(&self, id: &'static str, label: String) -> Stateful<Div> {
        self.navigation_tooltip(
            self.text(label.clone(), 12., self.palette.muted)
                .id(id)
                .min_w_0()
                .truncate(),
            label,
        )
    }

    pub(super) fn header_location(&self, available: f32, multiple_nodes: bool) -> Stateful<Div> {
        if self.help.is_some() {
            return div().id("header-location").min_w_0().child(
                self.text(
                    self.tr("使用帮助 · 本机临时会话", "Help · Temporary local chat"),
                    14.,
                    self.palette.text,
                )
                .truncate(),
            );
        }
        let title = self.title().to_owned();
        let mut ancestors = Vec::with_capacity(2);
        if self
            .node
            .as_ref()
            .is_some_and(|node| multiple_nodes || !node.is_local())
        {
            ancestors.push(self.navigation_node_label());
        }
        if self.session.is_some()
            && let Some(id) = conversation_project(&self.snapshot, self.session, self.project)
        {
            ancestors.push(project_name(&self.snapshot, id).to_owned());
        }
        let (visible, width) = visible_ancestors(available, ancestors.len());
        let mut row = div()
            .id("header-location")
            .flex()
            .items_center()
            .gap_1()
            .min_w_0();
        for name in ancestors.iter().take(visible) {
            row = row
                .child(
                    self.text(name.clone(), 12., self.palette.muted)
                        .max_w(px(width - 14.))
                        .min_w_0()
                        .truncate(),
                )
                .child(self.text("/", 12., self.palette.muted).flex_none());
        }
        ancestors.push(title.clone());
        self.navigation_tooltip(
            row.child(
                self.text(title, 14., self.palette.text)
                    .font_weight(FontWeight::MEDIUM)
                    .min_w_0()
                    .truncate(),
            ),
            ancestors.join(" / "),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn conversation_owns_its_project_even_if_sidebar_selection_differs() {
        let mut snapshot = Snapshot::fixture();
        assert_eq!(
            conversation_project(&snapshot, None, Some(1)),
            Some("pi-rust")
        );
        assert_eq!(
            conversation_project(&snapshot, Some(0), Some(1)),
            Some("rpi-work")
        );
        snapshot.projects[0].name = "桌面工作台".into();
        snapshot.sessions[0].title.clear();
        let id = conversation_project(&snapshot, Some(0), Some(1)).unwrap();
        assert_eq!(project_name(&snapshot, id), "桌面工作台");
        snapshot.projects.remove(0);
        let id = conversation_project(&snapshot, Some(0), Some(0)).unwrap();
        assert_eq!(project_name(&snapshot, id), "rpi-work");
        snapshot.sessions[0].project_id.clear();
        assert_eq!(conversation_project(&snapshot, Some(0), Some(1)), None);
        assert_eq!(conversation_project(&snapshot, Some(99), Some(1)), None);
        assert_eq!(conversation_project(&snapshot, None, None), None);
    }

    #[test]
    fn narrow_titlebar_hides_project_then_node_and_reserves_title_space() {
        assert_eq!(visible_ancestors(190., 2).0, 0);
        assert_eq!(visible_ancestors(275., 2).0, 1);
        assert_eq!(visible_ancestors(510., 2).0, 2);
        assert_eq!(visible_ancestors(510., 1).0, 1);
        for width in 160..1024 {
            let (n, each) = visible_ancestors(width as f32, 2);
            assert!(width as f32 - n as f32 * each >= 160.);
        }
    }
}
