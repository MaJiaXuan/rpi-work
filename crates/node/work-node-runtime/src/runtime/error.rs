use thiserror::Error;

/// Native protocol failures without an HTTP client or a workspace dependency.
/// These retain internal diagnostics; service adapters must redact as needed.
#[derive(Debug, Error)]
pub enum RuntimeError {
    #[error("invalid JSON: {0}")]
    Json(#[from] serde_json::Error),
    #[error("operation `{operation}` is unsupported by {protocol}")]
    Unsupported { operation: String, protocol: String },
    #[error("RPC transport error: {0}")]
    Rpc(String),
    #[error("ACP transport error: {0}")]
    Acp(String),
    #[error("agent protocol mismatch: {0}")]
    ProtocolMismatch(String),
    #[error("agent request timed out: {0}")]
    RequestTimeout(String),
    #[error("agent process failed: {0}")]
    Process(String),
    #[error("agent process exited: {0}")]
    ChildExited(String),
}

impl RuntimeError {
    /// Only trust the reserved ACP authentication code. Never echo the agent's
    /// diagnostic, which can contain environment values and login links.
    #[must_use]
    pub fn acp_auth_required(&self) -> bool {
        matches!(self, Self::Acp(detail) if serde_json::from_str::<serde_json::Value>(detail)
            .is_ok_and(|error| error["code"].as_i64() == Some(-32000)))
    }
}

impl From<work_node_api::api::AcpPermissionError> for RuntimeError {
    fn from(error: work_node_api::api::AcpPermissionError) -> Self {
        Self::Acp(error.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_the_authentication_code_reports_sign_in() {
        assert!(
            RuntimeError::Acp(r#"{"code":-32000,"message":"sign in"}"#.into()).acp_auth_required()
        );
        assert!(
            !RuntimeError::Acp(r#"{"code":-32603,"message":"-32000"}"#.into()).acp_auth_required()
        );
        assert!(!RuntimeError::Acp("authentication required".into()).acp_auth_required());
    }
}
