use serde::{Deserialize, Serialize};

/// Git state for the registered project's working tree.
#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProjectGit {
    pub branch: Option<String>,
    pub upstream: Option<String>,
    pub staged: usize,
    pub commits: Vec<GitCommit>,
    pub index_tree: Option<String>,
    /// A combined operation committed locally but could not confirm the push.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub push_failed: bool,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct GitCommit {
    pub id: String,
    pub subject: String,
    pub author: String,
    pub date: String,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(
    tag = "type",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum ProjectGitAction {
    Pull,
    Branch {
        name: String,
    },
    Commit {
        message: String,
        index_tree: String,
    },
    Push {
        branch: String,
        upstream: String,
        commit: String,
    },
    CommitAndPush {
        message: String,
        index_tree: String,
        branch: String,
        upstream: String,
        parent: String,
    },
    SetFilesStaged {
        paths: Vec<String>,
        staged: bool,
    },
    SetFileStaged {
        path: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        original_path: Option<String>,
        staged: bool,
    },
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GitCommitDraft {
    pub message: String,
    pub index_tree: String,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GitFileRevision {
    pub commit: GitCommit,
    pub path: String,
    pub previous_path: Option<String>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GitFileHistory {
    pub entries: Vec<GitFileRevision>,
    pub truncated: bool,
}
