//! Map only the model and thought selectors advertised by this ACP session.
//! Values and option IDs are opaque. Do not use the RPI command catalog here.
use super::{
    Choice, Choices, ConfigField, Evidence, ResultState, RuntimeState, SessionConfiguration,
    WorkspaceClient, bounded,
};
use serde_json::Value;

fn field_for(key: &str) -> Option<ConfigField> {
    match key {
        "model" => Some(ConfigField::Model),
        "thinking" | "thought_level" | "reasoning_effort" | "reasoning-effort" => {
            Some(ConfigField::Thinking)
        }
        _ => None,
    }
}

fn selector(schema: &SessionConfiguration, field: ConfigField) -> Option<&Value> {
    if schema.protocol != "acp" {
        return None;
    }
    schema.config_options.iter().find(|v| {
        v["type"] == "select"
            && v["id"].as_str().is_some_and(|id| {
                !id.is_empty()
                    && v["category"]
                        .as_str()
                        .and_then(field_for)
                        .or_else(|| field_for(id))
                        == Some(field)
            })
    })
}

fn current(schema: &SessionConfiguration, field: ConfigField) -> Option<String> {
    Some(
        selector(schema, field)?["currentValue"]
            .as_str()?
            .to_owned(),
    )
}

pub(super) fn runtime(schema: &SessionConfiguration) -> RuntimeState {
    RuntimeState {
        model_id: current(schema, ConfigField::Model),
        thinking_level: current(schema, ConfigField::Thinking),
        ..Default::default()
    }
}

pub(super) fn options(schema: &SessionConfiguration, field: ConfigField) -> Choices {
    let Some(opt) = selector(schema, field) else {
        return vec![];
    };
    let Some(items) = opt["options"].as_array() else {
        return vec![];
    };
    let mut choices = Vec::new();
    for group in items {
        let entries = group["options"]
            .as_array()
            .map_or_else(|| std::slice::from_ref(group), Vec::as_slice);
        for entry in entries {
            let Some(value) = entry["value"].as_str().filter(|s| !s.is_empty()) else {
                continue;
            };
            let label = entry["name"]
                .as_str()
                .filter(|n| !n.is_empty())
                .unwrap_or(value);
            let choice = Choice::Agent {
                option: opt["id"].as_str().unwrap().to_owned(),
                value: value.into(),
                thinking: field == ConfigField::Thinking,
            };
            choices.push((choice, label.to_owned()));
        }
    }
    choices
}

pub(super) async fn update(
    client: &WorkspaceClient,
    id: &str,
    choice: &Choice,
    check: bool,
) -> ResultState {
    let Choice::Agent { option, value, .. } = choice else {
        unreachable!()
    };
    let read = || bounded("读取 Agent 配置", client.session_configuration(id));
    if !check {
        let Ok(schema) = read().await else {
            return ResultState::Rejected("无法核对 Agent 支持的选项。".into());
        };
        if !options(&schema, choice.field())
            .iter()
            .any(|(c, _)| c == choice)
        {
            return ResultState::Rejected("Agent 已不再提供此选项。".into());
        }
        if let Err(err) = bounded(
            "更新 Agent 配置",
            client.set_session_config_option(id, option, Value::String(value.clone())),
        )
        .await
            && super::session_action::rejection(&err).is_some()
        {
            return ResultState::Rejected("Agent 拒绝了这项设置。".into());
        }
    }
    match read().await {
        Ok(schema)
            if selector(&schema, choice.field())
                .is_some_and(|o| o["id"] == *option && o["currentValue"] == *value) =>
        {
            ResultState::Verified
        }
        _ => ResultState::Uncertain(Evidence::Unknown, "未能确认 Agent 配置，请核对。".into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn negotiated_ids_and_groups_are_preserved() {
        let mut schema = SessionConfiguration {
            protocol: "acp".into(),
            supported_commands: vec![],
            config_options: vec![
                json!({"id":"vendor-choice","type":"select","category":"model","currentValue":"vendor/a/b","options":[{"group":"provider","options":[{"name":"A","value":"vendor/a/b"}]}]}),
                json!({"id":"thought_level","type":"select","currentValue":"high","options":[{"name":"High","value":"high"}]}),
                json!({"id":"mode","type":"select","currentValue":"bypass","options":[{"value":"bypass"}]}),
            ],
        };
        let state = runtime(&schema);
        let models = options(&schema, ConfigField::Model);
        assert_eq!(models.len(), 1);
        assert!(models[0].0.matches(&state));
        assert!(
            matches!(&models[0].0,Choice::Agent{option,value,..} if option=="vendor-choice" && value=="vendor/a/b")
        );
        assert!(options(&schema, ConfigField::Thinking)[0].0.matches(&state));
        schema.protocol = "rpi".into();
        assert!(options(&schema, ConfigField::Model).is_empty());
    }
}
