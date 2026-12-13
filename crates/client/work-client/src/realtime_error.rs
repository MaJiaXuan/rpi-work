//! Both WebSocket clients expose only reviewed diagnostics from remote peers.
use crate::ClientError;
use work_core::api::realtime::{RealtimeError, RealtimeErrorCode, SessionConflict};

pub(super) fn remote_error(error: &RealtimeError) -> ClientError {
    if error.code == RealtimeErrorCode::Conflict {
        return ClientError::Api {
            status: reqwest::StatusCode::CONFLICT,
            message: SessionConflict::from_message(&error.message)
                .message()
                .into(),
        };
    }
    realtime_error(error.code)
}

pub(super) fn realtime_error(code: RealtimeErrorCode) -> ClientError {
    let status = match code {
        RealtimeErrorCode::InvalidInput => reqwest::StatusCode::BAD_REQUEST,
        RealtimeErrorCode::AccessDenied => reqwest::StatusCode::FORBIDDEN,
        RealtimeErrorCode::NotFound => reqwest::StatusCode::NOT_FOUND,
        RealtimeErrorCode::Conflict => reqwest::StatusCode::CONFLICT,
        RealtimeErrorCode::LimitExceeded => reqwest::StatusCode::TOO_MANY_REQUESTS,
        RealtimeErrorCode::Unsupported => reqwest::StatusCode::NOT_IMPLEMENTED,
        RealtimeErrorCode::UnsupportedContent => reqwest::StatusCode::UNSUPPORTED_MEDIA_TYPE,
        RealtimeErrorCode::Unavailable => reqwest::StatusCode::SERVICE_UNAVAILABLE,
        _ => reqwest::StatusCode::INTERNAL_SERVER_ERROR,
    };
    ClientError::Api {
        status,
        message: "remote realtime operation failed".into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn conflict_details_must_be_known_and_match_the_code() {
        let mut error = RealtimeError {
            code: RealtimeErrorCode::Conflict,
            message: SessionConflict::SkillName.message().into(),
        };
        assert!(
            remote_error(&error)
                .to_string()
                .ends_with(SessionConflict::SkillName.message())
        );
        error.code = RealtimeErrorCode::Internal;
        assert!(!remote_error(&error).to_string().contains("SKILL.md"));
        error.code = RealtimeErrorCode::Conflict;
        error.message = "secret /private/token".into();
        let ClientError::Api { status, message } = remote_error(&error) else {
            panic!()
        };
        assert_eq!(status, reqwest::StatusCode::CONFLICT);
        assert_eq!(message, SessionConflict::Other.message());
    }
}
