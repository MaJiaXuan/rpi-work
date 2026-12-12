//! Name editor opened from the inspector's browser profile menu.

use super::Shell;
use gpui::{
    Context, Corner, Div, Entity, EntityInputHandler, Subscription, Window, anchored, deferred,
    div, prelude::*, px,
};
use gpui_component::input::{Input, InputEvent, InputState};

pub(super) struct ProfileForm {
    input: Entity<InputState>,
    error: Option<String>,
    _events: Subscription,
}

impl Shell {
    pub(super) fn start_browser_profile_form(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let placeholder = self.tr("容器名称", "Container name");
        let input = cx.new(|cx| InputState::new(window, cx).placeholder(placeholder));
        let events = cx.subscribe_in(&input, window, |shell, _, event, window, cx| match event {
            InputEvent::PressEnter { secondary: false } => shell.submit_browser_profile(window, cx),
            InputEvent::Change => {
                if let Some(form) = &mut shell.browser.profile_form
                    && form.error.take().is_some()
                {
                    cx.notify();
                }
            }
            _ => {}
        });
        input.update(cx, |input, cx| input.focus(window, cx));
        self.browser.profile_form = Some(ProfileForm {
            input,
            error: None,
            _events: events,
        });
        cx.notify();
    }

    fn submit_browser_profile(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(form) = &self.browser.profile_form else {
            return;
        };
        let name = form.input.read(cx).value();
        let result = self
            .create_browser_profile(&name, cx)
            .and_then(|(id, _)| self.open_browser_profile(None, &id, window, cx));
        match result {
            Ok(_) => self.browser.profile_form = None,
            Err(error) => {
                if let Some(form) = &mut self.browser.profile_form {
                    form.error = Some(error);
                    form.input.update(cx, |input, cx| input.focus(window, cx));
                }
            }
        }
        cx.notify();
    }

    fn cancel_browser_profile_form(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.browser.profile_form = None;
        self.layout.inspector_focus.focus(window);
        cx.notify();
    }

    pub(super) fn browser_profile_editor(&self, form: &ProfileForm, cx: &Context<Self>) -> Div {
        let palette = self.palette;
        let input = form.input.clone();
        let editor = div()
            .id("browser-profile-editor")
            .occlude()
            .w(px(268.0))
            .flex()
            .flex_col()
            .gap_2()
            .p_3()
            .rounded(px(8.0))
            .bg(palette.bg)
            .border_1()
            .border_color(palette.line)
            .shadow_md()
            .capture_key_down(
                cx.listener(move |shell, event: &gpui::KeyDownEvent, window, cx| {
                    if event.keystroke.key == "escape"
                        && !event.keystroke.modifiers.modified()
                        && input.update(cx, |input, cx| {
                            input.marked_text_range(window, cx).is_none()
                        })
                    {
                        shell.cancel_browser_profile_form(window, cx);
                        window.prevent_default();
                        cx.stop_propagation();
                    }
                }),
            )
            .on_mouse_down_out(cx.listener(|shell, _, _, cx| {
                shell.browser.profile_form = None;
                cx.notify();
            }))
            .child(self.text(
                self.tr("创建命名容器", "Create Named Container"),
                14.0,
                palette.text,
            ))
            .child(Input::new(&form.input))
            .when_some(form.error.as_ref(), |editor, error| {
                editor.child(self.text(error.clone(), 12.0, palette.danger))
            })
            .child(
                div()
                    .flex()
                    .justify_end()
                    .gap_2()
                    .child(
                        self.dialog_button(
                            "cancel-browser-profile",
                            self.tr("取消", "Cancel"),
                            true,
                            false,
                        )
                        .tab_index(0)
                        .on_click(cx.listener(|shell, _, window, cx| {
                            shell.cancel_browser_profile_form(window, cx)
                        })),
                    )
                    .child(
                        self.dialog_button(
                            "create-browser-profile",
                            self.tr("创建并打开", "Create and Open"),
                            true,
                            true,
                        )
                        .tab_index(0)
                        .on_click(cx.listener(|shell, _, window, cx| {
                            shell.submit_browser_profile(window, cx)
                        })),
                    ),
            );
        div().absolute().right_0().top_full().child(
            deferred(
                anchored()
                    .anchor(Corner::TopRight)
                    .snap_to_window_with_margin(px(8.0))
                    .child(editor),
            )
            .with_priority(5),
        )
    }
}
