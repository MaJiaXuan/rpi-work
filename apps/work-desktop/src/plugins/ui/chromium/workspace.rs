//! A session has one foreground account. A grid tile is a preview, never an agent target.
use super::*;
use crate::shell::browser::{MAX_TILES, tile_columns};
use gpui::{App, Div, Stateful};

pub(in crate::shell) struct View {
    panes: Vec<Entity<Pane>>,
    current: usize,
    grid: bool,
    palette: Palette,
}
impl View {
    pub(in crate::shell) fn new(
        palette: Palette,
        revision: u64,
        plugin: String,
        digest: String,
        session: String,
        cx: &mut Context<Self>,
    ) -> Self {
        let pane = cx.new(|cx| Pane::new(palette, revision, plugin, digest, session, cx));
        Self::observe(&pane, cx);
        Self {
            panes: vec![pane],
            current: 0,
            grid: false,
            palette,
        }
    }
    fn observe(pane: &Entity<Pane>, cx: &mut Context<Self>) {
        cx.observe(pane, |_, _, cx| cx.notify()).detach();
    }
    fn add(&mut self, cx: &mut Context<Self>) {
        if self.panes.len() >= MAX_TILES {
            return;
        }
        let p = self.panes[self.current].read(cx);
        let (revision, plugin, digest, session) = (
            p.revision,
            p.plugin.clone(),
            p.digest.clone(),
            p.session.clone(),
        );
        let pane = cx.new(|cx| Pane::new(self.palette, revision, plugin, digest, session, cx));
        Self::observe(&pane, cx);
        self.panes.push(pane);
        self.select(self.panes.len() - 1, false, cx);
    }
    fn remove(&mut self, cx: &mut Context<Self>) {
        if self.panes.len() <= 1 || self.panes[self.current].read(cx).worker.is_some() {
            return;
        }
        self.panes.remove(self.current);
        self.select(self.current.min(self.panes.len() - 1), false, cx);
    }
    fn select(&mut self, index: usize, grid: bool, cx: &mut Context<Self>) {
        if index >= self.panes.len() {
            return;
        }
        self.current = index;
        self.grid = grid && self.panes.len() > 1;
        for (i, pane) in self.panes.iter().enumerate() {
            pane.update(cx, |p, cx| {
                let foreground = i == index && !self.grid;
                if !foreground && p.foreground {
                    if p.worker.is_some() {
                        p.revoke(cx);
                    }
                    p.pressed = false;
                }
                p.foreground = foreground;
                p.in_grid = self.grid;
                cx.notify();
            });
        }
        cx.notify();
    }
    pub(in crate::shell) fn suspend(&mut self, cx: &mut Context<Self>) {
        self.panes[self.current].update(cx, |p, cx| p.suspend(cx));
    }
    pub(in crate::shell) fn ticket(&self, cx: &App) -> Option<impl Fn() -> bool + use<>> {
        if self.grid {
            return None;
        }
        self.panes[self.current].read(cx).ticket()
    }
    pub(in crate::shell) fn agent(
        &mut self,
        op: &str,
        args: Value,
        cx: &mut Context<Self>,
    ) -> Result<oneshot::Receiver<Reply>, String> {
        if self.grid {
            return Err("请先选中一个账号。".into());
        }
        self.panes[self.current].update(cx, |p, cx| p.agent(op, args, cx))
    }
    fn chip(&self, id: impl Into<gpui::ElementId>, text: String, active: bool) -> Stateful<Div> {
        let p = self.palette;
        div()
            .id(id)
            .flex_none()
            .rounded_md()
            .cursor_pointer()
            .px_2()
            .py_1()
            .text_size(px(12.))
            .bg(if active { p.subtle } else { p.bg })
            .text_color(if active { p.keyword } else { p.text })
            .hover(move |s| s.bg(p.hover))
            .child(text)
    }
    fn grid(&self, cx: &Context<Self>) -> Div {
        let columns = tile_columns(self.panes.len());
        let p = self.palette;
        let mut grid = div().flex().flex_col().flex_1().min_h_0().gap_1().p_1();
        for (row, group) in self.panes.chunks(columns).enumerate() {
            let mut line = div().flex().flex_1().min_h_0().gap_1();
            for (col, pane) in group.iter().enumerate() {
                let index = row * columns + col;
                let account = pane.read(cx);
                let image = account.frame.as_ref().map(|f| f.image.clone());
                let subtitle = account
                    .frame
                    .as_ref()
                    .and_then(|f| {
                        f.route
                            .as_ref()
                            .filter(|r| r.active)
                            .map(engine::route::Progress::summary)
                            .or_else(|| f.jobs.first().map(tasks::Job::summary))
                            .or_else(|| f.route.as_ref().map(engine::route::Progress::summary))
                    })
                    .unwrap_or_else(|| {
                        if let Some(f) = &account.frame {
                            f.page.origin.clone()
                        } else if account.worker.is_some() {
                            "启动中".into()
                        } else {
                            "点击打开".into()
                        }
                    });
                let name = account.name(index);
                let card = div()
                    .id(("account-preview", index))
                    .debug_selector(move || format!("chromium-preview-{index}"))
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_w_0()
                    .min_h_0()
                    .overflow_hidden()
                    .rounded_md()
                    .border_1()
                    .border_color(if index == self.current {
                        p.keyword
                    } else {
                        p.line
                    })
                    .cursor_pointer()
                    .bg(p.subtle)
                    .child(div().truncate().px_1().py_1().child(name))
                    .child(
                        canvas(
                            |_, _, _| (),
                            move |bounds, _, window, _| {
                                if let Some(image) = image {
                                    let size = image.size(0);
                                    let scale = (f32::from(bounds.size.width)
                                        / size.width.0 as f32)
                                        .min(f32::from(bounds.size.height) / size.height.0 as f32);
                                    let w = px(size.width.0 as f32 * scale);
                                    let h = px(size.height.0 as f32 * scale);
                                    let area = Bounds::new(
                                        gpui::point(
                                            bounds.origin.x + (bounds.size.width - w) / 2.,
                                            bounds.origin.y + (bounds.size.height - h) / 2.,
                                        ),
                                        gpui::size(w, h),
                                    );
                                    let _ = window.paint_image(
                                        area,
                                        Default::default(),
                                        image,
                                        0,
                                        false,
                                    );
                                }
                            },
                        )
                        .flex_1()
                        .min_h_0()
                        .w_full(),
                    )
                    .child(
                        div()
                            .truncate()
                            .px_1()
                            .py_1()
                            .text_size(px(11.))
                            .text_color(p.muted)
                            .child(subtitle),
                    )
                    .on_click(cx.listener(move |v, _, _, cx| v.select(index, false, cx)));
                line = line.child(card);
            }
            for _ in group.len()..columns {
                line = line.child(div().flex_1().min_w_0());
            }
            grid = grid.child(line);
        }
        grid
    }
}
impl Render for View {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = self.palette;
        let count = self.panes.len();
        let mut bar = div()
            .flex()
            .items_center()
            .flex_none()
            .px_1()
            .py_1()
            .border_b_1()
            .border_color(p.line);
        let tabs = div()
            .id("accounts")
            .flex()
            .flex_1()
            .min_w_0()
            .overflow_x_scroll()
            .children(self.panes.iter().enumerate().map(|(i, pane)| {
                let account = pane.read(cx);
                let mut name = account.name(i);
                if let Some(route) = account.active_route() {
                    name.push_str(" · ");
                    name.push_str(route.state);
                } else if let Some(route) = account.frame.as_ref().and_then(|f| {
                    f.route
                        .as_ref()
                        .filter(|_| !f.jobs.iter().any(tasks::Job::active))
                }) {
                    name.push_str(" · ");
                    name.push_str(route.state);
                } else if let Some(job) = account.frame.as_ref().and_then(|f| f.jobs.first()) {
                    name.push_str(" · ");
                    name.push_str(job.title());
                }
                self.chip(("account", i), name, !self.grid && i == self.current)
                    .max_w(px(125.))
                    .truncate()
                    .on_click(cx.listener(move |v, _, _, cx| v.select(i, false, cx)))
            }));
        bar = bar.child(tabs);
        if count > 1 {
            bar = bar.child(
                self.chip(
                    "grid",
                    if self.grid {
                        "单页".into()
                    } else {
                        format!("并排 {count}")
                    },
                    self.grid,
                )
                .debug_selector(|| "chromium-grid".to_string())
                .on_click(cx.listener(|v, _, _, cx| v.select(v.current, !v.grid, cx))),
            );
        }
        if count < MAX_TILES {
            bar = bar.child(
                self.chip("add", "＋账号".into(), false)
                    .debug_selector(|| "chromium-add".to_string())
                    .on_click(cx.listener(|v, _, _, cx| v.add(cx))),
            );
        }
        if !self.grid && count > 1 && self.panes[self.current].read(cx).worker.is_none() {
            bar = bar.child(
                self.chip("remove", "移除".into(), false)
                    .on_click(cx.listener(|v, _, _, cx| v.remove(cx))),
            );
        }
        let mut body = div()
            .flex()
            .flex_col()
            .size_full()
            .min_h_0()
            .min_w_0()
            .text_size(px(12.))
            .bg(p.bg)
            .text_color(p.text)
            .child(bar);
        if self.grid {
            body = body.child(self.grid(cx)).child(
                div()
                    .p_1()
                    .text_color(p.muted)
                    .child("点击预览进入账号 · 并排时 AI 操作已停用"),
            );
        } else {
            body = body.child(
                div()
                    .flex_1()
                    .min_h_0()
                    .min_w_0()
                    .child(self.panes[self.current].clone()),
            );
        }
        body
    }
}

#[cfg(all(test, feature = "ui-tests"))]
#[gpui::test]
fn chromium_grid_limits_accounts_and_selects_only_one(cx: &mut gpui::TestAppContext) {
    cx.update(|cx| gpui_component::init(cx));
    let mut handle = None;
    let (_, cx) = cx.add_window_view(|window, cx| {
        let p = Palette::from_theme(&crate::theme::presets()[0], false, false);
        let view = cx.new(|cx| {
            View::new(
                p,
                1,
                "rpi-browser".into(),
                "a".repeat(64),
                "local".into(),
                cx,
            )
        });
        handle = Some(view.clone());
        gpui_component::Root::new(view, window, cx)
    });
    let view = handle.unwrap();
    cx.simulate_resize(gpui::size(px(480.), px(690.)));
    cx.run_until_parked();
    let add = cx.debug_bounds("chromium-add").unwrap();
    cx.simulate_click(add.center(), Default::default());
    cx.run_until_parked();
    cx.update(|_, cx| {
        view.update(cx, |v, cx| {
            assert_eq!(v.panes.len(), 2);
            for _ in 0..9 {
                v.add(cx);
            }
            assert_eq!(v.panes.len(), MAX_TILES);
            assert_eq!(v.current, 8);
        })
    });
    cx.run_until_parked();
    let grid = cx.debug_bounds("chromium-grid").unwrap();
    cx.simulate_click(grid.center(), Default::default());
    cx.run_until_parked();
    cx.update(|_, cx| {
        view.update(cx, |v, cx| {
            assert!(v.grid);
            assert!(v.panes.iter().all(|pane| !pane.read(cx).foreground));
            assert!(v.agent("status", Value::Null, cx).is_err());
        })
    });
    let first = cx.debug_bounds("chromium-preview-0").unwrap();
    let last = cx.debug_bounds("chromium-preview-8").unwrap();
    assert!(first.size.width > px(100.) && first.size.height > px(100.));
    assert!(last.origin.x > first.origin.x && last.origin.y > first.origin.y);
    assert!(last.origin.x + last.size.width <= px(481.));
    let middle = cx.debug_bounds("chromium-preview-4").unwrap();
    cx.simulate_click(middle.center(), Default::default());
    cx.run_until_parked();
    cx.update(|_, cx| {
        view.update(cx, |v, cx| {
            assert!(!v.grid);
            assert_eq!(v.current, 4);
            assert_eq!(
                v.panes
                    .iter()
                    .filter(|pane| pane.read(cx).foreground)
                    .count(),
                1
            );
            v.remove(cx);
            assert_eq!(v.panes.len(), 8);
            assert!(v.panes[v.current].read(cx).foreground);
        })
    });
}

#[cfg(all(test, feature = "ui-tests"))]
#[gpui::test]
#[ignore = "requires installed Chromium and CHROMIUM_TAR"]
fn chromium_pair_live_preview(cx: &mut gpui::TestAppContext) {
    use std::{
        env,
        io::{Read, Write},
        net::TcpListener,
        thread,
    };
    use work_host::plugins::Store;
    let tar = std::path::PathBuf::from(env::var_os("CHROMIUM_TAR").expect("set CHROMIUM_TAR"))
        .canonicalize()
        .unwrap();
    // Isolate the real registry, persistent profiles and native browser children.
    if env::var_os("WORK_TEST_CHROMIUM_PAIR_CHILD").is_none() {
        let root = tempfile::tempdir().unwrap();
        let home = root.path().canonicalize().unwrap();
        let result = std::process::Command::new(env::current_exe().unwrap())
            .args(["--ignored", "chromium_pair_live_preview", "--nocapture"])
            .env("WORK_TEST_CHROMIUM_PAIR_CHILD", "1")
            .env("CHROMIUM_TAR", tar)
            .env("RPI_WORK_CONFIG_DIR", &home)
            .current_dir(&home)
            .status()
            .unwrap();
        assert!(result.success());
        assert!(home.join("chromium-profiles").is_dir());
        return;
    }
    let root = env::current_dir().unwrap();
    assert_eq!(work_client::native_config_directory(), Some(root.clone()));
    assert!(root.read_dir().unwrap().next().is_none());
    let (archive, bytes) = work_plugin_api::Archive::read(&tar, env!("CARGO_PKG_VERSION")).unwrap();
    let store = Store::install_with_inspector_grants(
        &archive,
        None,
        None,
        ["desktop.chromium".to_string()].into(),
    )
    .unwrap()
    .commit_with_archive(&bytes)
    .unwrap();
    let record = &store.records()[0];
    assert_eq!(record.manifest.id, "rpi-browser");
    let site = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = format!("http://{}/", site.local_addr().unwrap());
    thread::spawn(move || {
        for mut stream in site.incoming().flatten() {
            thread::spawn(move || {
                let mut buf = [0; 2048];
                let _ = stream.read(&mut buf);
                let _=stream.write_all(b"HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nConnection: close\r\n\r\n<!doctype html><body>ready<span>finished</span><input type=file multiple></body>");
            });
        }
    });
    cx.update(|cx| gpui_component::init(cx));
    let mut handle = None;
    let (_, cx) = cx.add_window_view(|window, cx| {
        let palette = Palette::from_theme(&crate::theme::presets()[0], false, false);
        let view = cx.new(|cx| {
            View::new(
                palette,
                store.revision,
                record.manifest.id.clone(),
                record.sha256.clone(),
                "fixture".into(),
                cx,
            )
        });
        handle = Some(view.clone());
        gpui_component::Root::new(view, window, cx)
    });
    let view = handle.unwrap();
    cx.simulate_resize(gpui::size(px(520.), px(720.)));
    cx.run_until_parked();
    let wait = |cx: &mut gpui::VisualTestContext, check: &dyn Fn(&App) -> bool| {
        let limit = Instant::now() + Duration::from_secs(50);
        while !cx.update(|_, app| check(app)) {
            assert!(Instant::now() < limit, "timed out waiting for native pane");
            thread::sleep(Duration::from_millis(40));
            cx.background_executor
                .advance_clock(Duration::from_millis(300));
            cx.run_until_parked();
        }
    };
    for (index, name) in ["demo-a", "demo-b"].into_iter().enumerate() {
        if index == 1 {
            cx.update(|_, app| view.update(app, |v, cx| v.add(cx)));
            cx.run_until_parked();
        }
        let pane = cx.update(|_, app| view.read(app).panes[index].clone());
        cx.update(|window, app| {
            pane.update(app, |p, cx| {
                p.profile
                    .as_ref()
                    .unwrap()
                    .update(cx, |f, cx| f.set_value(name, window, cx));
                p.address
                    .as_ref()
                    .unwrap()
                    .update(cx, |f, cx| f.set_value(address.clone(), window, cx));
                p.start(window, cx);
            })
        });
        wait(cx, &|app| {
            let p = pane.read(app);
            assert!(p.worker.is_some(), "{:?}", p.error);
            p.frame.as_ref().is_some_and(|f| f.page.address == address)
        });
        cx.update(|_, app| {
            pane.update(app, |p, cx| {
                let page = p.frame.as_ref().unwrap().page.clone();
                p.send(Event::Grant(page, false), cx);
            })
        });
        wait(cx, &|app| {
            pane.read(app)
                .frame
                .as_ref()
                .is_some_and(|f| f.access == Some(false))
        });
        let mut response = cx.update(|_, app| {
            view.update(app, |v, cx| {
                v.agent("watch", json!({"conditions":["never"]}), cx)
                    .unwrap()
            })
        });
        let limit = Instant::now() + Duration::from_secs(10);
        loop {
            if let Ok(result) = response.try_recv() {
                assert_eq!(result.unwrap()["status"], "pending");
                break;
            }
            assert!(Instant::now() < limit);
            thread::sleep(Duration::from_millis(20));
        }
        cx.update(|_, app| {
            pane.update(app, |p, cx| {
                let page = p.frame.as_ref().unwrap().page.clone();
                p.send(
                    Event::Watch(page, vec!["ready".into(), "finished".into()]),
                    cx,
                );
            })
        });
        wait(cx, &|app| {
            pane.read(app)
                .frame
                .as_ref()
                .is_some_and(|f| f.jobs.len() == 2)
        });
    }
    let ticket = cx.update(|_, app| view.read(app).ticket(app).unwrap());
    cx.update(|_, app| view.update(app, |v, cx| v.select(1, true, cx)));
    assert!(!ticket());
    wait(cx, &|app| {
        view.read(app).panes.iter().all(|pane| {
            pane.read(app).frame.as_ref().is_some_and(|f| {
                f.access.is_none()
                    && f.jobs.len() == 1
                    && !f.jobs[0].agent
                    && f.jobs[0].title() == "完成"
            })
        })
    });
    let first = cx.debug_bounds("chromium-preview-0").unwrap();
    cx.simulate_click(first.center(), Default::default());
    cx.run_until_parked();
    cx.update(|_, app| {
        view.update(app, |v, cx| {
            assert_eq!(v.current, 0);
            assert!(!v.grid);
            assert!(v.agent("snapshot", json!({}), cx).is_err());
        })
    });
    let click = |cx: &mut gpui::VisualTestContext, id: &'static str| {
        let rect = cx.debug_bounds(id).expect(id);
        cx.simulate_click(rect.center(), Default::default());
        cx.run_until_parked();
    };
    click(cx, "chromium-batch");
    let test_files = tempfile::tempdir().unwrap();
    let files = ["order1.pdf", "order2.pdf"]
        .iter()
        .map(|name| {
            let p = test_files.path().join(name);
            std::fs::write(&p, b"sample").unwrap();
            p
        })
        .collect();
    let selection = attachments::Selection::batch(files, false).unwrap();
    let pane = cx.update(|_, app| view.read(app).panes[0].clone());
    cx.update(|_, app| {
        pane.update(app, |p, cx| {
            assert!(p.batch_panel);
            p.fixture_selection(selection, cx)
        })
    });
    cx.run_until_parked();
    click(cx, "batch-remove-0");
    click(cx, "batch-approve");
    assert!(cx.has_pending_prompt());
    cx.simulate_prompt_answer("取消");
    cx.run_until_parked();
    cx.update(|_, app| assert!(pane.read(app).frame.as_ref().unwrap().upload.is_none()));
    click(cx, "batch-approve");
    cx.simulate_prompt_answer("授权此清单");
    cx.run_until_parked();
    wait(cx, &|app| {
        pane.read(app)
            .frame
            .as_ref()
            .and_then(|f| f.upload)
            .is_some_and(|u| u.total == 1)
    });
    let call = |cx: &mut gpui::VisualTestContext, op: &str, args: Value| {
        let mut rx = cx.update(|_, app| view.update(app, |v, cx| v.agent(op, args, cx).unwrap()));
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            if let Ok(reply) = rx.try_recv() {
                break reply.unwrap();
            }
            assert!(Instant::now() < deadline);
            thread::sleep(Duration::from_millis(10));
        }
    };
    let status = call(cx, "upload_status", json!({}));
    assert_eq!(status["status"], "ready");
    assert!(!status.to_string().contains("order"));
    let receipt = call(cx, "upload_next", json!({"ticket":status["ticket"]}));
    assert_eq!(receipt["attached"], 1);
    cx.update(|_, app| {
        view.update(app, |v, cx| {
            v.select(1, false, cx);
            v.select(0, false, cx);
            assert!(
                v.agent("upload_next", json!({"ticket":status["ticket"]}), cx)
                    .is_err()
            );
        })
    });
    cx.run_until_parked();
    click(cx, "chromium-task-list");
    click(cx, "chromium-route-start");
    cx.update(|window, app| {
        pane.update(app, |p, cx| {
            assert!(p.route_editor);
            p.route_input.as_ref().unwrap().update(cx, |f, cx| {
                f.set_value("/orders | ready\n/reports | finished", window, cx)
            });
        })
    });
    cx.run_until_parked();
    click(cx, "chromium-route-review");
    assert!(cx.has_pending_prompt());
    cx.simulate_prompt_answer("取消");
    cx.run_until_parked();
    cx.update(|_, app| assert!(pane.read(app).active_route().is_none()));
    click(cx, "chromium-route-review");
    cx.simulate_prompt_answer("开始检查");
    cx.run_until_parked();
    wait(cx, &|app| pane.read(app).active_route().is_some());
    click(cx, "chromium-route-pause");
    wait(cx, &|app| {
        pane.read(app).active_route().is_some_and(|r| r.paused)
    });
    click(cx, "chromium-route-pause");
    wait(cx, &|app| {
        pane.read(app).active_route().is_some_and(|r| !r.paused)
    });
    cx.update(|_, app| view.update(app, |v, cx| v.select(1, false, cx)));
    cx.run_until_parked();
    wait(cx, &|app| {
        pane.read(app)
            .frame
            .as_ref()
            .and_then(|f| f.route.as_ref())
            .is_some_and(|r| !r.active)
    });
    cx.update(|_, app| {
        view.update(app, |v, cx| {
            assert_eq!(v.current, 1);
            let result = pane
                .read(cx)
                .frame
                .as_ref()
                .unwrap()
                .route
                .as_ref()
                .unwrap();
            assert_eq!(result.completed, 2, "{result:?}");
            assert_eq!(
                v.panes[1].read(cx).frame.as_ref().unwrap().page.address,
                address
            );
        })
    });
    cx.update(|_, app| {
        view.update(app, |v, cx| {
            for pane in &v.panes {
                pane.update(cx, |p, cx| p.exit(cx));
            }
        })
    });
    // Wait for both workers to release the profile locks before deleting the fixture.
    let deadline = Instant::now() + Duration::from_secs(12);
    for entry in root.join("chromium-profiles").read_dir().unwrap() {
        let lock = std::fs::File::options()
            .write(true)
            .open(entry.unwrap().path().join("lock"))
            .unwrap();
        while let Err(error) = lock.try_lock() {
            assert!(Instant::now() < deadline, "lock release: {error:?}");
            thread::sleep(Duration::from_millis(50));
        }
    }
}
