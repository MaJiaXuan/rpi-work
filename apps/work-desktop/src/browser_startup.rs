//! WebView2 creation pumps Win32 messages while waiting for its COM callbacks.

use gpui::{App, AsyncWindowContext, Window};
use std::{cell::RefCell, rc::Rc};

pub(super) fn schedule<T: 'static, V: 'static>(
    window: &Window,
    cx: &App,
    state: &Rc<RefCell<T>>,
    create: impl FnOnce(&mut AsyncWindowContext) -> V + 'static,
    finish: impl FnOnce(&mut T, V) + 'static,
) {
    // window.defer still runs inside App::update. A foreground task keeps the
    // STA but releases GPUI before WebView2 dispatches unrelated UI events.
    // A second tab must not start another nested message loop in the first.
    static CREATION: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
    let state = Rc::downgrade(state);
    window
        .spawn(cx, async move |cx| {
            let _guard = CREATION.lock().await;
            if state.strong_count() == 0 {
                return;
            }
            let result = create(cx);
            if let Some(state) = state.upgrade() {
                finish(&mut state.borrow_mut(), result);
                let _ = cx.update(|window, _| window.refresh());
            }
        })
        .detach();
}

#[cfg(all(test, feature = "ui-tests"))]
#[gpui::test]
fn startup_allows_window_updates_and_discards_closed_tabs(cx: &mut gpui::TestAppContext) {
    let cx = cx.add_empty_window();
    let tab = Rc::new(RefCell::new("first"));
    let during_creation = Rc::downgrade(&tab);
    cx.update(|window, cx| {
        let _mount = tab.borrow_mut();
        schedule(
            window,
            cx,
            &tab,
            move |cx| {
                // WebView2 can dispatch a navigation before returning its controller.
                cx.update(|_, _| *during_creation.upgrade().unwrap().borrow_mut() = "second")
                    .expect("window must be available during WebView2 startup");
            },
            |address, ()| {
                assert_eq!(*address, "second");
                *address = "ready";
            },
        );
    });
    cx.run_until_parked();
    assert_eq!(*tab.borrow(), "ready");

    cx.update(|window, cx| {
        let closed = Rc::new(RefCell::new(()));
        schedule(
            window,
            cx,
            &closed,
            |_| panic!("created a closed tab"),
            |_, ()| unreachable!(),
        );
        let closing = Rc::new(RefCell::new(()));
        let last_owner = closing.clone();
        schedule(
            window,
            cx,
            &closing,
            move |_| drop(last_owner),
            |_, ()| panic!("published after close"),
        );
    });
    cx.run_until_parked();
}
