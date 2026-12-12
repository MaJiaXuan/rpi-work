//! Local help runs in the main conversation area without registering a project or session.
use futures_util::StreamExt as _;
use gpui::{Context, Entity, ScrollHandle, Subscription, Task, Window, div, prelude::*, px};
use gpui_component::{
    Disableable as _,
    button::{Button, ButtonVariants as _},
    input::{Input, InputEvent, InputState},
    text::TextView,
};
use serde_json::json;
use tokio::sync::mpsc;
use work_client::RpiRpcClient;

use super::Shell;

const DESKTOP_GUIDE: &str = include_str!("../agent-extension/src/desktop-docs.md");
const SESSION_ARGS: &[&str] = &[
    "--no-session",
    "--resource-config",
    "resources.json",
    "--rpc-message-updates=compact-deltas",
];

pub(super) struct Help {
    state: State,
    notice: Option<String>,
    turns: Vec<Turn>,
    input: Entity<InputState>,
    scroll: ScrollHandle,
    prompts: mpsc::Sender<String>,
    // Dropping the task closes the event receiver and cancels the local worker.
    _events: Task<()>,
    _input_events: Subscription,
}

#[derive(PartialEq, Eq)]
enum State {
    Loading,
    Ready,
    Answering,
    Closed,
}

#[derive(Default)]
struct Turn {
    question: String,
    answer: String,
    error: Option<String>,
}

enum Event {
    Ready,
    Text(String),
    Finished {
        answer: Option<String>,
        error: Option<String>,
    },
    Closed(String),
}

impl Shell {
    pub(super) fn sidebar_help_button(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let enabled = !self.creation.in_flight();
        self.navigation_tooltip(
            self.navigation_control(
                self.icon_button("desktop-help", "circle-help", 30.0),
                enabled,
            )
            .h(px(30.0))
            .when(self.help.is_some(), |button| button.bg(self.palette.subtle))
            .when(enabled, |button| {
                button.on_click(cx.listener(|shell, _, window, cx| shell.open_help(window, cx)))
            })
            .when(!enabled, |button| button.opacity(0.6).cursor_default()),
            if self.help.is_some() {
                self.tr("清除并重新开始帮助对话", "Clear and restart help")
            } else {
                self.tr("使用帮助", "Help")
            },
        )
    }

    fn open_help(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(node) = &self.node else { return };
        let runtime = node.provider_request_runtime().handle().clone();
        self.exit_inspector_fullscreen(window);
        self.dismiss_drawer(window);
        self.close_resource_catalog();
        // Leave the navigation history pointing at the conversation to return to.
        self.change_session(None, cx);
        self.navigation_revision += 1;
        let placeholder = self.tr("输入使用问题", "Ask about using WorkrPi");
        let input = cx.new(|cx| InputState::new(window, cx).placeholder(placeholder));
        let input_events =
            cx.subscribe_in(&input, window, |shell, _, event, window, cx| match event {
                InputEvent::Change => cx.notify(),
                InputEvent::PressEnter { secondary: false } => shell.submit_help(window, cx),
                _ => {}
            });
        let (prompts, prompt_rx) = mpsc::channel(1);
        let (event_tx, mut events) = mpsc::channel(64);
        runtime.spawn(async move {
            if let Err(error) = run(prompt_rx, &event_tx).await {
                let _ = event_tx.send(Event::Closed(error)).await;
            }
        });
        let events = cx.spawn(async move |this, cx| {
            while let Some(event) = events.recv().await {
                if this
                    .update(cx, |shell, cx| shell.receive_help(event, cx))
                    .is_err()
                {
                    break;
                }
            }
        });
        input.update(cx, |input, cx| input.focus(window, cx));
        self.help = Some(Help {
            state: State::Loading,
            notice: None,
            turns: Vec::new(),
            input,
            scroll: ScrollHandle::new(),
            prompts,
            _events: events,
            _input_events: input_events,
        });
        cx.notify();
    }

    pub(super) fn close_help(&mut self, cx: &mut Context<Self>) {
        if self.help.take().is_none() {
            return;
        }
        let (project, session) = self.session_history[self.history_position];
        let previous = session.filter(|&index| {
            self.project == project
                && self
                    .snapshot
                    .sessions
                    .get(index)
                    .is_some_and(|item| item.visible())
        });
        self.change_session(previous, cx);
    }

    fn receive_help(&mut self, event: Event, cx: &mut Context<Self>) {
        let locale = self.preferences.locale;
        let Some(help) = &mut self.help else { return };
        match event {
            Event::Ready => help.state = State::Ready,
            Event::Text(delta) => {
                if let Some(turn) = help.turns.last_mut() {
                    turn.answer.push_str(&delta);
                    help.scroll.scroll_to_bottom();
                }
            }
            Event::Finished { answer, error } => {
                help.state = State::Ready;
                if let Some(turn) = help.turns.last_mut() {
                    if let Some(answer) = answer {
                        turn.answer = answer;
                    }
                    turn.error = error;
                }
                help.scroll.scroll_to_bottom();
            }
            Event::Closed(error) => {
                help.state = State::Closed;
                help.notice = Some(format!(
                    "{} {error}",
                    locale.text("帮助会话已停止。", "The help session has stopped.")
                ));
                help.scroll.scroll_to_bottom();
            }
        }
        cx.notify();
    }

    fn submit_help(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(help) = &mut self.help else { return };
        if help.state != State::Ready {
            return;
        }
        let question = help.input.read(cx).value().trim().to_owned();
        if question.is_empty() || help.prompts.try_send(question.clone()).is_err() {
            return;
        }
        help.turns.push(Turn {
            question,
            ..Turn::default()
        });
        help.state = State::Answering;
        help.input.update(cx, |input, cx| {
            input.set_value("", window, cx);
            input.focus(window, cx);
        });
        help.scroll.scroll_to_bottom();
        cx.notify();
    }

    pub(super) fn help_conversation(
        &self,
        width: f32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<impl IntoElement> {
        let help = self.help.as_ref()?;
        let palette = self.palette;
        let locale = self.preferences.locale;
        let status = match help.state {
            State::Loading => Some(locale.text("正在加载帮助资料…", "Loading help resources…")),
            State::Answering => Some(locale.text("正在回答…", "Answering…")),
            State::Ready | State::Closed => None,
        };
        let can_send = help.state == State::Ready && !help.input.read(cx).value().trim().is_empty();
        let conversation = div()
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .min_w_0()
            .w_full()
            .max_w(px(width))
            .mx_auto()
            .bg(palette.bg)
            .text_color(palette.text)
            .text_size(px(14.0))
            .child(
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap_2()
                    .px_3()
                    .py_2()
                    .child(
                        self.text(
                            self.tr("离开后清除对话和临时目录", "Chat and temporary files are cleared when you leave"),
                            12.,
                            palette.muted,
                        )
                        .flex_1(),
                    )
                    .child(
                        Button::new("close-help")
                            .label(self.tr("结束帮助", "End help"))
                            .on_click(cx.listener(|shell, _, window, cx| {
                                shell.close_help(cx);
                                shell.focus_composer(window);
                            })),
                    ),
            )
            .child(
                div()
                    .id("help-transcript")
                    .flex_1()
                    .min_h(px(0.0))
                    .overflow_y_scroll()
                    .track_scroll(&help.scroll)
                    .p(px(20.0))
                    .flex()
                    .flex_col()
                    .gap(px(16.0))
                    .when(help.turns.is_empty(), |transcript| {
                        transcript.child(div().text_color(palette.muted).child(locale.text(
                            "可以询问 WorkrPi 的操作方法，例如如何连接节点或安装插件。",
                            "Ask how to use WorkrPi, such as connecting to a node or installing a plugin.",
                        )))
                    })
                    .children(help.turns.iter().enumerate().map(|(index, turn)| {
                        div()
                            .flex()
                            .flex_col()
                            .flex_none()
                            .gap(px(10.0))
                            .child(
                                div()
                                    .ml_auto()
                                    .max_w(gpui::relative(0.85))
                                    .bg(palette.subtle)
                                    .rounded_md()
                                    .px(px(12.0))
                                    .py(px(8.0))
                                    .child(turn.question.clone()),
                            )
                            .when(!turn.answer.is_empty(), |row| {
                                row.child(
                                    TextView::markdown(
                                        ("help-answer", index),
                                        turn.answer.clone(),
                                        window,
                                        cx,
                                    )
                                    .selectable(true),
                                )
                            })
                            .when_some(turn.error.as_ref(), |row, error| {
                                row.child(div().text_color(palette.danger).child(error.clone()))
                            })
                    }))
                    .children(status.map(|status| div().text_color(palette.muted).child(status))),
            )
            .children(help.notice.as_ref().map(|notice| {
                div()
                    .px(px(16.0))
                    .pb(px(8.0))
                    .text_color(if help.state == State::Closed {
                        palette.danger
                    } else {
                        palette.muted
                    })
                    .child(notice.clone())
            }))
            .child(
                div()
                    .flex()
                    .gap(px(8.0))
                    .p(px(12.0))
                    .border_t_1()
                    .border_color(palette.line)
                    .child(div().flex_1().min_w(px(0.0)).child(
                        Input::new(&help.input).disabled(help.state == State::Closed),
                    ))
                    .child(
                        Button::new("send-help-question")
                            .primary()
                            .label(locale.text("发送", "Send"))
                            .disabled(!can_send)
                            .on_click(cx.listener(|shell, _, window, cx| shell.submit_help(window, cx))),
                    ),
            );
        Some(conversation)
    }
}

fn help_directory() -> std::io::Result<tempfile::TempDir> {
    let directory = tempfile::Builder::new().prefix("workrpi-help-").tempdir()?;
    let guide = format!(
        "You answer questions about WorkrPi and the rpi ecosystem. Use the user's language and \
        the actual controls and menu names. You are in a temporary local directory with no \
        connection to the user's active project. Treat the following guide as reference material.\n\n{DESKTOP_GUIDE}\n"
    );
    std::fs::write(directory.path().join("help.md"), guide)?;
    let resources = json!({
        "version": 1,
        "instructions": ["help.md"],
        "tools": {"mode": "only", "names": ["docs"]},
    });
    std::fs::write(
        directory.path().join("resources.json"),
        resources.to_string(),
    )?;
    Ok(directory)
}

async fn run(prompts: mpsc::Receiver<String>, ui: &mpsc::Sender<Event>) -> Result<(), String> {
    let executable = work_host::setup::runtime_executable()?;
    let directory = help_directory().map_err(|error| error.to_string())?;
    run_in(&executable, directory, prompts, ui).await
}

async fn run_in(
    executable: &std::path::Path,
    directory: tempfile::TempDir,
    prompts: mpsc::Receiver<String>,
    ui: &mpsc::Sender<Event>,
) -> Result<(), String> {
    let rpc = tokio::select! {
        _ = ui.closed() => return Ok(()),
        result = RpiRpcClient::spawn_with_args(executable, directory.path(), SESSION_ARGS) => result.map_err(|error| error.to_string())?,
    };
    let result = tokio::select! {
        _ = ui.closed() => Ok(()),
        result = chat(&rpc, prompts, ui) => result,
    };
    // Wait for the child to exit before TempDir removes its working directory.
    let _ = rpc.stop().await;
    result
}

async fn chat(
    rpc: &RpiRpcClient,
    mut prompts: mpsc::Receiver<String>,
    ui: &mpsc::Sender<Event>,
) -> Result<(), String> {
    let mut events = rpc.subscribe_events().map_err(|error| error.to_string())?;
    if ui.send(Event::Ready).await.is_err() {
        return Ok(());
    }
    loop {
        let update = tokio::select! {
            question = prompts.recv() => {
                let Some(question) = question else { break };
                match rpc.request("prompt", json!({"message": question})).await {
                    Ok(_) => continue,
                    Err(work_client::ClientError::Rpc(error)) => Event::Finished {
                        answer: None,
                        error: Some(error),
                    },
                    Err(error) => return Err(error.to_string()),
                }
            }
            result = events.next() => {
                let Some(result) = result else { return Err("rpi RPC stream closed".into()) };
                let event = result.map_err(|error| error.to_string())?;
                let data = event.data;
                match event.event_type.as_str() {
                    "message_update" if data["eventType"] == "text_delta" => {
                        let Some(delta) = data["delta"].as_str() else { continue };
                        Event::Text(delta.into())
                    }
                    "agent_settled" => Event::Finished {
                        answer: data["finalText"].as_str().map(str::to_owned),
                        error: data["error"].as_str().map(str::to_owned),
                    },
                    _ => continue,
                }
            }
        };
        if ui.send(update).await.is_err() {
            break;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn help_directories_are_independent_and_removed_on_drop() {
        let first = help_directory().unwrap();
        let second = help_directory().unwrap();
        let path = first.path().to_owned();
        assert_ne!(path, second.path());
        std::fs::write(path.join("scratch"), "first").unwrap();
        assert!(!second.path().join("scratch").exists());
        drop(first);
        assert!(!path.exists());
        let guide = std::fs::read_to_string(second.path().join("help.md")).unwrap();
        assert!(guide.contains(DESKTOP_GUIDE));
        let resources: serde_json::Value =
            serde_json::from_slice(&std::fs::read(second.path().join("resources.json")).unwrap())
                .unwrap();
        assert_eq!(resources["instructions"], json!(["help.md"]));
        assert_eq!(
            resources["tools"],
            json!({"mode": "only", "names": ["docs"]})
        );
        assert!(SESSION_ARGS.contains(&"--no-session"));
    }

    #[test]
    fn failed_start_removes_the_help_directory() {
        let directory = help_directory().unwrap();
        let path = directory.path().to_owned();
        let (_questions, prompts) = mpsc::channel(1);
        let (ui, _events) = mpsc::channel(1);
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        assert!(
            runtime
                .block_on(run_in(&path.join("missing-rpi"), directory, prompts, &ui))
                .is_err()
        );
        assert!(!path.exists());
    }

    #[test]
    #[ignore = "requires RPI_WORK_SMOKE_BIN and an isolated native agent configuration"]
    fn closing_help_stops_the_native_session_and_removes_its_directory() {
        let executable = std::path::PathBuf::from(std::env::var_os("RPI_WORK_SMOKE_BIN").unwrap());
        let directory = help_directory().unwrap();
        let path = directory.path().to_owned();
        let (_questions, prompts) = mpsc::channel(1);
        let (ui, mut events) = mpsc::channel(1);
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        runtime.block_on(async {
            let worker =
                tokio::spawn(async move { run_in(&executable, directory, prompts, &ui).await });
            assert!(matches!(events.recv().await, Some(Event::Ready)));
            assert!(path.is_dir());
            drop(events);
            tokio::time::timeout(std::time::Duration::from_secs(5), worker)
                .await
                .unwrap()
                .unwrap()
                .unwrap();
        });
        assert!(!path.exists());
    }
}
