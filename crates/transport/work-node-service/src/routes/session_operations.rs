//! One command/config/Dialog mapping for HTTP and realtime. No new owner or
//! arbitrary HTTP/JSON-RPC envelope forwarding is introduced here.
use super::{ApiError, StatusCode, text};
use crate::ServerState;
use serde_json::{Value, json};
use work_node_api::api::realtime::RealtimeOperationKind;
use work_node_runtime::workspace::CommandOrigin;

pub(crate) async fn perform(
    state: &ServerState,
    session_id: &str,
    kind: RealtimeOperationKind,
    body: &Value,
) -> Result<Value, ApiError> {
    let workspace = &state.workspace;
    match kind {
        RealtimeOperationKind::SessionCommand => Ok(json!(
            workspace
                .command_from::<Value>(
                    session_id,
                    body.clone(),
                    if state.mobile_app {
                        CommandOrigin::App
                    } else {
                        CommandOrigin::Unspecified
                    }
                )
                .await?
        )),
        RealtimeOperationKind::SetConfiguration => {
            let value = body
                .get("value")
                .ok_or_else(|| ApiError(StatusCode::BAD_REQUEST, "missing value".into()))?;
            Ok(workspace
                .set_session_config_option(session_id, text(body, "configId")?, value.clone())
                .await?)
        }
        RealtimeOperationKind::DialogResponse | RealtimeOperationKind::CancelDialog => {
            let request_id = text(body, "requestId")?;
            let fields = body.as_object().ok_or_else(|| {
                ApiError(StatusCode::BAD_REQUEST, "invalid dialog response".into())
            })?;
            if fields
                .keys()
                .any(|key| !matches!(key.as_str(), "requestId" | "answer" | "cancelled"))
            {
                return Err(ApiError(
                    StatusCode::BAD_REQUEST,
                    "unknown dialog response field".into(),
                ));
            }
            match (kind, body.get("answer"), body.get("cancelled")) {
                (RealtimeOperationKind::DialogResponse, Some(answer), None) => Ok(workspace
                    .dialog_response(session_id, request_id, answer.clone())
                    .await?),
                (RealtimeOperationKind::CancelDialog, None, Some(Value::Bool(true))) => {
                    Ok(workspace.cancel_dialog(session_id, request_id).await?)
                }
                _ => Err(ApiError(
                    StatusCode::BAD_REQUEST,
                    "provide answer or cancelled:true".into(),
                )),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use work_node_api::api::realtime::{RealtimeErrorCode, SessionConflict};

    #[test]
    fn conflicts_preserve_only_public_session_diagnostics() {
        for reason in [
            SessionConflict::SkillFile,
            SessionConflict::SkillName,
            SessionConflict::SavedModel,
            SessionConflict::SkillState,
            SessionConflict::Busy,
        ] {
            let error = ApiError(StatusCode::CONFLICT, reason.message().into()).into_realtime();
            assert_eq!(error.code, RealtimeErrorCode::Conflict);
            assert_eq!(error.message, reason.message());
        }
        let error = ApiError(StatusCode::CONFLICT, "private prompt /path".into()).into_realtime();
        assert_eq!(error.message, SessionConflict::Other.message());
        let uncertain = ApiError(
            StatusCode::GATEWAY_TIMEOUT,
            SessionConflict::SkillFile.message().into(),
        )
        .into_realtime();
        assert_eq!(uncertain.code, RealtimeErrorCode::OutcomeUnknown);
    }
}
