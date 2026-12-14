//! File actions shared by the end-of-turn summary and the Git changes list.
use super::{Shell, tool_files::project_path};
use crate::{data::Snapshot, icons::icon};
use gpui::{Context, Div, ElementId, Stateful, prelude::*, px};
use std::path::{Path, PathBuf};
use work_core::api::ChangedFile;

#[derive(Clone, Copy)]
pub(super) enum Change<'a> {
    Turn(&'a str),
    Git(&'a ChangedFile),
}

#[derive(Debug, PartialEq, Eq)]
enum Target {
    Current(String),
    Preview { project: String, path: String },
    Reveal(PathBuf),
}

impl<'a> Change<'a> {
    fn path(self) -> &'a str {
        match self {
            Self::Turn(path) => path,
            Self::Git(file) => &file.path,
        }
    }

    pub(super) fn deleted(self) -> bool {
        matches!(self, Self::Git(file) if file.status == "deleted" || file.status.contains('D'))
    }

    fn target(self, snapshot: &Snapshot, current: usize, local: bool) -> Option<Target> {
        let path = self.path();
        if let Self::Git(_) = self {
            // Git supplies an exact project-relative name, including any leading '@'.
            return (!self.deleted()).then(|| Target::Current(path.to_owned()));
        }
        let selected = snapshot.projects.get(current)?;
        if let Some(relative) = project_path(path, &selected.path) {
            return Some(Target::Current(relative));
        }
        // A tool can return an absolute path in a different checkout. Never
        // guess from the basename or reinterpret a relative path in a sibling.
        if !(path.starts_with('/')
            || path.starts_with("\\\\")
            || path.as_bytes().get(1) == Some(&b':'))
            || path.contains(char::is_control)
            || path.split(['/', '\\']).any(|part| part == "..")
        {
            return None;
        }
        if let Some((project, relative)) = snapshot
            .registered_projects()
            .filter(|(index, _)| *index != current)
            .filter_map(|(_, project)| project_path(path, &project.path).map(|p| (project, p)))
            .max_by_key(|(project, _)| project.path.len())
        {
            return Some(Target::Preview {
                project: project.id.clone(),
                path: relative,
            });
        }
        // An unregistered local file can be revealed explicitly, but is never
        // read by the workbench. Remote paths must stay on their own node.
        (local
            && Path::new(path).is_absolute()
            && !path.starts_with("//")
            && !path.starts_with("\\\\"))
        .then(|| Target::Reveal(path.into()))
    }
}

impl Shell {
    pub(super) fn change_location_button(
        &self,
        id: impl Into<ElementId>,
        change: Change<'_>,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        let session = self.session;
        let action = self.node.as_ref().and_then(|node| {
            let index = self.project?;
            let project = self.snapshot.projects.get(index)?;
            if project.removed
                || (matches!(change, Change::Turn(_))
                    && self.snapshot.sessions.get(session?)?.project_id != project.id)
            {
                return None;
            }
            let target = change.target(&self.snapshot, index, node.is_local())?;
            Some((target, project.id.clone(), node.clone()))
        });
        let hint = match action.as_ref().map(|(target, ..)| target) {
            Some(Target::Current(_)) => {
                self.tr("打开文件并在文件树中定位", "Open and Reveal in File Tree")
            }
            Some(Target::Preview { .. }) => {
                self.tr("预览其他项目中的文件", "Preview File in Another Project")
            }
            Some(Target::Reveal(_)) => self.tr("在文件管理器中显示", "Reveal in File Manager"),
            None => self.tr("当前无法定位此文件", "File location unavailable"),
        };
        let enabled = action.is_some();
        let keyboard = match change {
            Change::Turn(_) => self.layout.overlay.is_none(),
            Change::Git(_) => self.project_keyboard_enabled(),
        };
        let button = self.navigation_control(
            self.button(id, "")
                .size(px(24.))
                .px_0()
                .debug_selector(|| match change {
                    Change::Turn(path) => format!("turn-source/{path}"),
                    Change::Git(file) => format!("change-source/{}", file.path),
                })
                .child(icon("folder", 14., self.palette.info).flex_none()),
            keyboard && enabled,
        );
        self.navigation_tooltip(button, format!("{hint} · {}", change.path()))
            .when(!enabled, |button| button.opacity(0.4).cursor_default())
            .on_click(cx.listener(move |shell, _, window, cx| {
                cx.stop_propagation();
                let Some((target, project, node)) = &action else {
                    return;
                };
                if shell.session != session
                    || !shell.node.as_ref().is_some_and(|n| n.same_connection(node))
                    || !shell
                        .project
                        .and_then(|i| shell.snapshot.projects.get(i))
                        .is_some_and(|p| !p.removed && p.id == *project)
                {
                    return;
                }
                match target {
                    Target::Current(path) => shell.locate_source_in_tree(project, path, window, cx),
                    Target::Preview { project, path } => {
                        shell.preview_change_source(project, path, window, cx);
                    }
                    Target::Reveal(path) => cx.reveal_path(path),
                }
            }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn turn_paths_stay_on_their_node_and_use_the_most_specific_registered_root() {
        let mut snapshot = Snapshot::fixture();
        snapshot.projects[0].path = "/work/app".into();
        snapshot.projects[1].path = "/work/plugins".into();
        let mut parent = snapshot.projects[1].clone();
        parent.id = "parent".into();
        parent.path = "/work".into();
        snapshot.projects.push(parent);
        for path in ["docs/intro.md", "/work/app/docs/intro.md"] {
            assert_eq!(
                Change::Turn(path).target(&snapshot, 0, false),
                Some(Target::Current("docs/intro.md".into()))
            );
        }
        let other = Change::Turn("/work/plugins/docs/intro.md");
        assert_eq!(
            other.target(&snapshot, 0, false),
            Some(Target::Preview {
                project: snapshot.projects[1].id.clone(),
                path: "docs/intro.md".into()
            })
        );
        snapshot.projects[1].removed = true;
        snapshot.projects[2].removed = true;
        assert_eq!(other.target(&snapshot, 0, false), None);
        #[cfg(unix)]
        assert_eq!(
            other.target(&snapshot, 0, true),
            Some(Target::Reveal(other.path().into()))
        );
        for path in [
            "../plugins/docs/intro.md",
            "/work/app/../other",
            "file:///tmp/file",
            "//host/path",
            "/work/invalid\n",
        ] {
            assert_eq!(
                Change::Turn(path).target(&snapshot, 0, true),
                None,
                "{path}"
            );
        }
        snapshot.projects[1].removed = false;
        snapshot.projects[1].path = r"C:\Projects\Plugins".into();
        assert_eq!(
            Change::Turn(r"c:\projects\plugins\docs\intro.md").target(&snapshot, 0, false),
            Some(Target::Preview {
                project: snapshot.projects[1].id.clone(),
                path: "docs/intro.md".into()
            })
        );
    }
}
