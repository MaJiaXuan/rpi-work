//! Resolve explicit file references without searching by basename. Never turn
//! a linked checkout into a registered project or a write target.
use super::{
    LocalError, LocalWorkspace, WorkspaceError, decode, directory::browsable, resources::invalid,
    workspace,
};
use std::path::Path;
use work_node_api::api::{FileContent, ProjectFileLocation, ProjectImage};

fn relative_to<'a>(path: &'a str, root: &str) -> Option<&'a str> {
    let root = root.trim_end_matches('/');
    let prefix = path.get(..root.len())?;
    if prefix == root || (cfg!(windows) && prefix.eq_ignore_ascii_case(root)) {
        path[root.len()..].strip_prefix('/')
    } else {
        None
    }
}

impl LocalWorkspace {
    pub async fn file_location(
        &self,
        project_id: &str,
        path: &str,
    ) -> Result<ProjectFileLocation, WorkspaceError> {
        let project =
            workspace::Project::new(&self.project_root(project_id)?).map_err(LocalError::from)?;
        if path.is_empty()
            || path.len() > 4096
            || path.contains(char::is_control)
            || path.contains('\\')
            || path.starts_with("//")
            || path.split('/').any(|p| matches!(p, "." | ".."))
        {
            return Err(invalid("invalid file location"));
        }
        let primary = project.path.replace('\\', "/");
        let (root, relative) = if Path::new(path).is_absolute() {
            let linked = workspace::worktree_paths(&project).await;
            std::iter::once(primary.clone())
                .chain(linked.into_iter().map(|s| s.replace('\\', "/")))
                .filter_map(|root| relative_to(path, &root).map(|relative| (root, relative)))
                .max_by_key(|(root, _)| root.len())
                .ok_or_else(|| invalid("file is outside the project and its Git worktrees"))?
        } else {
            (primary.clone(), path)
        };
        let relative_path = Path::new(relative);
        if relative.contains(':')
            || relative
                .split('/')
                .any(|part| part.is_empty() || part.ends_with(['.', ' ']))
            || !browsable(relative_path)
        {
            return Err(invalid("restricted file location"));
        }
        let unavailable = || invalid("not a browsable file in this checkout");
        let base = Path::new(&root).canonicalize().map_err(|_| unavailable())?;
        let actual = base
            .join(relative_path)
            .canonicalize()
            .map_err(|_| unavailable())?;
        if !actual.strip_prefix(&base).is_ok_and(browsable) || !actual.is_file() {
            return Err(unavailable());
        }
        Ok(ProjectFileLocation {
            worktree: root != primary,
            root,
            path: relative.to_owned(),
        })
    }

    pub async fn checkout_file(&self, id: &str, path: &str) -> Result<FileContent, WorkspaceError> {
        let location = self.file_location(id, path).await?;
        let project = workspace::Project::new(&self.project_root(id)?).map_err(LocalError::from)?;
        let mut file: FileContent =
            decode(workspace::file_at(&project, &location.root, &location.path).await)?;
        if file.path != location.path {
            return Err(invalid("checkout file path does not match request"));
        }
        file.path = location.absolute_path();
        Ok(file)
    }

    pub async fn checkout_image(
        &self,
        id: &str,
        path: &str,
    ) -> Result<ProjectImage, WorkspaceError> {
        let location = self.file_location(id, path).await?;
        let project = workspace::Project::new(&self.project_root(id)?).map_err(LocalError::from)?;
        let image = workspace::image_at(&project, &location.root, &location.path)
            .await
            .map_err(|(kind, _)| LocalError::Service {
                kind,
                message: "checkout image unavailable".into(),
            })?;
        Ok(ProjectImage {
            bytes: image.bytes,
            media_type: image.media_type.into(),
        })
    }
}
