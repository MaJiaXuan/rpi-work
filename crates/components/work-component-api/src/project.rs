//! Stable wire names for local project panels. Only queries may also be
//! requested through the desktop tools' read-only interface.
macro_rules! project_capabilities {
    (queries { $($query:ident => $read:literal),+ $(,)? }
     panel { $($action:ident => $name:literal),+ $(,)? }) => {
        #[derive(Clone, Copy, Debug, PartialEq, Eq)]
        pub enum ProjectQuery { $($query),+ }

        #[derive(Clone, Copy, Debug, PartialEq, Eq)]
        pub enum ProjectCapability { Query(ProjectQuery), $($action),+ }

        pub const PROJECT_OPERATIONS: &[&str] = &[$($read,)+ $($name),+];

        impl ProjectCapability {
            #[must_use]
            pub fn parse(name: &str) -> Option<Self> {
                match name {
                    $($read => Some(Self::Query(ProjectQuery::$query)),)+
                    $($name => Some(Self::$action),)+
                    _ => None,
                }
            }
        }
    };
}

project_capabilities! {
    queries {
        List => "desktop.files.list",
        Read => "desktop.files.read",
        Search => "desktop.files.search",
        Status => "desktop.git.status",
        Diff => "desktop.git.diff",
        History => "desktop.git.history",
    }
    panel {
        Save => "desktop.files.save",
        Task => "desktop.tasks.run",
        TaskStatus => "desktop.tasks.status",
        Get => "desktop.network.get",
        Agent => "desktop.agent.run",
    }
}
