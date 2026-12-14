//! Optional StatusNotifierItem. Background mode also works without a session bus.
use crate::background::Labels;
use gpui::App;
use ksni::{MenuItem, TrayMethods, menu::StandardItem};
use std::sync::LazyLock;
use tokio::sync::{mpsc, watch};

static LABELS: LazyLock<watch::Sender<Labels>> =
    LazyLock::new(|| watch::Sender::new(Labels::DEFAULT));

pub(crate) fn set_menu_labels(labels: Labels) {
    LABELS.send_if_modified(|current| std::mem::replace(current, labels) != labels);
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Action {
    Open,
    Background,
    Quit,
}

struct Tray {
    actions: mpsc::Sender<Action>,
    labels: Labels,
}

impl ksni::Tray for Tray {
    fn id(&self) -> String {
        "com.pirust.rpiwork".into()
    }

    fn title(&self) -> String {
        crate::PRODUCT_NAME.into()
    }

    fn icon_pixmap(&self) -> Vec<ksni::Icon> {
        static ICON: LazyLock<ksni::Icon> = LazyLock::new(|| {
            let image =
                image::load_from_memory(include_bytes!("../../../assets/branding/rpi-256.png"))
                    .expect("bundled WorkrPi icon")
                    .thumbnail(32, 32);
            let mut data = image.to_rgba8().into_raw();
            // StatusNotifierItem specifies ARGB32 in network byte order.
            for pixel in data.as_chunks_mut::<4>().0 {
                pixel.rotate_right(1);
            }
            ksni::Icon {
                width: image.width() as i32,
                height: image.height() as i32,
                data,
            }
        });
        vec![ICON.clone()]
    }

    fn activate(&mut self, _: i32, _: i32) {
        let _ = self.actions.try_send(Action::Open);
    }

    fn menu(&self) -> Vec<MenuItem<Self>> {
        let item = |label: &str, action| {
            StandardItem {
                label: label.into(),
                activate: Box::new(move |tray: &mut Self| {
                    let _ = tray.actions.try_send(action);
                }),
                ..Default::default()
            }
            .into()
        };
        vec![
            item(self.labels.open, Action::Open),
            item(self.labels.enter, Action::Background),
            MenuItem::Separator,
            item(self.labels.quit, Action::Quit),
        ]
    }
}

pub(crate) fn initialize(cx: &App) {
    let (actions, mut events) = mpsc::channel(8);
    let mut labels = LABELS.subscribe();
    let tray = Tray {
        actions,
        labels: *labels.borrow_and_update(),
    };
    cx.spawn(async move |cx| {
        // Watch for a panel that starts after WorkrPi or restarts mid-session.
        let Ok(handle) = tray.assume_sni_available(true).spawn().await else {
            return;
        };
        let _ = cx.update(|cx| {
            let shutdown = handle.clone();
            cx.on_app_quit(move |_| shutdown.shutdown()).detach();
        });
        while labels.changed().await.is_ok() {
            let next = *labels.borrow_and_update();
            if handle.update(|tray| tray.labels = next).await.is_none() {
                break;
            }
        }
    })
    .detach();
    // Keep all window and editor operations on GPUI's foreground thread.
    cx.spawn(async move |cx| {
        while let Some(action) = events.recv().await {
            let _ = cx.update(|cx| match action {
                Action::Open => {
                    for window in cx.windows() {
                        let _ = window.update(cx, |_, window, _| window.activate_window());
                    }
                }
                Action::Background => crate::background::open_panel(cx),
                Action::Quit => crate::shell::exit_guard::quit(cx),
            });
        }
    })
    .detach();
}

#[cfg(test)]
mod tests {
    use super::*;
    use ksni::Tray as _;

    #[test]
    fn tray_click_and_menu_dispatch_distinct_actions() {
        let (actions, mut events) = mpsc::channel(8);
        let mut tray = Tray {
            actions,
            labels: Labels::DEFAULT,
        };
        tray.activate(0, 0);
        assert_eq!(events.try_recv(), Ok(Action::Open));
        for entry in tray.menu() {
            if let MenuItem::Standard(item) = entry {
                (item.activate)(&mut tray);
            }
        }
        assert_eq!(events.try_recv(), Ok(Action::Open));
        assert_eq!(events.try_recv(), Ok(Action::Background));
        assert_eq!(events.try_recv(), Ok(Action::Quit));
        let icon = &tray.icon_pixmap()[0];
        assert_eq!(icon.data.len(), 32 * 32 * 4);
    }
}
