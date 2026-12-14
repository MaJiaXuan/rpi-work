//! Run a fixed test command only against the most recently staged integration.
//! Logs stay in memory. A separately reviewed excerpt can go to the coordinator.
use super::*;
use crate::data::project_task::{self, Outcome, Suite};
#[derive(Deserialize)]
#[serde(tag = "operation", rename_all = "camelCase", deny_unknown_fields)]
pub(crate) enum Verification {
    Verify {
        id: String,
        token: String,
        suite: Suite,
    },
    Diagnose {
        id: String,
        token: String,
        text: String,
    },
}
impl Verification {
    pub(crate) fn parse(value: Value) -> Result<Self, String> {
        let req: Self = serde_json::from_value(value).map_err(|_| "无效的验收操作。")?;
        if let Self::Diagnose { text, .. } = &req
            && (text.len() > 2400
                || text.trim().is_empty()
                || text
                    .chars()
                    .any(|c| c.is_control() && !matches!(c, '\n' | '\t')))
        {
            return Err("请提供 1–2400 字节的诊断说明。".into());
        }
        Ok(req)
    }
    fn target<'a>(&self, b: &'a Batch, root: &str) -> Result<&'a Value, String> {
        let (id, token) = match self {
            Self::Verify { id, token, .. } | Self::Diagnose { id, token, .. } => (id, token),
        };
        let r = b.integration.as_ref().ok_or("请先试合并。")?;
        if id != &b.id
            || b.root != Path::new(root)
            || token.is_empty()
            || r["token"] != *token
            || r["stale"] == true
            || b.checking
            || b.active()
        {
            return Err("批次正在处理或集成结果已更新，请重新核对。".into());
        }
        match self {
            Self::Verify { .. } if !r["error"].is_null() || !r["tree"].is_string() => {
                Err("请先完成一次无冲突的试合并。".into())
            }
            Self::Diagnose { .. }
                if r["error"].is_null()
                    && !matches!(
                        r["verification"]["status"].as_str(),
                        Some("failed" | "timeout" | "changed" | "error")
                    ) =>
            {
                Err("未找到可诊断的失败结果。".into())
            }
            _ => Ok(r),
        }
    }
}
struct Target {
    root: PathBuf,
    path: PathBuf,
    branch: String,
    tree: String,
    base: String,
}
impl Target {
    fn validate(&self) -> Result<(), String> {
        let p = &self.path;
        let common = ["rev-parse", "--path-format=absolute", "--git-common-dir"];
        if p.canonicalize().ok().as_ref() != Some(p)
            || git(p, &common)? != git(&self.root, &common)?
            || git(p, &["branch", "--show-current"])? != self.branch
            || git(p, &["rev-parse", "HEAD"])? != self.base
            || git(p, &["write-tree"])? != self.tree
            || !git(
                p,
                &[
                    "diff",
                    "--no-ext-diff",
                    "--no-textconv",
                    "--name-only",
                    "--",
                ],
            )?
            .is_empty()
            || !git(p, &["ls-files", "--others", "--exclude-standard"])?.is_empty()
        {
            return Err("集成分支、暂存内容或工作目录已改变，请检查后重新试合并。".into());
        }
        Ok(())
    }
}
impl Node {
    pub(crate) fn verification_review(
        &self,
        owner: &Owner,
        req: &Verification,
        root: &str,
    ) -> Result<(&'static str, String, &'static str), String> {
        let shared = self.flows.find(owner).ok_or("批次不可用。")?;
        let b = shared.lock().map_err(|_| "批次不可用。")?;
        let r = req.target(&b, root)?;
        let path = r["path"].as_str().ok_or("集成路径无效。")?;
        Ok(match req {
            Verification::Verify { suite, .. } => (
                "运行集成验收？",
                format!(
                    "{}\n\n{path}\n\n仅运行一次，最长 180 秒。测试可能以当前用户权限执行项目代码、修改文件或访问网络。工作树不提供系统隔离。输出末尾会显示在本机面板，可能包含敏感信息。",
                    suite.label()
                ),
                "运行验收",
            ),
            Verification::Diagnose { text, .. } => (
                "请协调者分析失败原因？",
                format!(
                    "发送目标、成员报告摘录、集成状态和以下文本到本批次的协调会话（{}）。可能产生一次模型费用。请确认已移除敏感信息。仅生成可编辑建议。\n\n{text}",
                    team::label(b.coordinator_model.as_ref())
                ),
                "发送并分析",
            ),
        })
    }
    pub(crate) fn verify_flow(
        &self,
        owner: &Owner,
        req: Verification,
        root: &str,
    ) -> Result<Value, String> {
        let all = self.flows.0.lock().map_err(|_| "批次不可用。")?;
        let shared = all
            .iter()
            .find(|s| s.lock().is_ok_and(|b| &b.owner == owner))
            .ok_or("批次不可用。")?
            .clone();
        let mut b = shared.lock().map_err(|_| "批次不可用。")?;
        let r = req.target(&b, root)?;
        let suite = match req {
            Verification::Diagnose { text, .. } => {
                let evidence = json!({"applied":r["applied"],"conflict":r["error"],"verification":r["verification"],"excerpt":text});
                b.integration.as_mut().unwrap()["token"] = json!(token());
                coordinator::diagnose(
                    &mut b,
                    &shared,
                    self.client.clone(),
                    self.runtime.handle(),
                    evidence,
                );
                return Ok(json!({"submitted":true}));
            }
            Verification::Verify { suite, .. } => suite,
        };
        let target = Target {
            root: b.root.clone(),
            base: b.base.clone(),
            path: r["path"].as_str().ok_or("缺少集成目录。")?.into(),
            branch: r["branch"].as_str().ok_or("缺少分支。")?.into(),
            tree: r["tree"].as_str().unwrap().into(),
        };
        b.delivering = true;
        b.coordinator.invalidate();
        b.test_log.clear();
        let r = b.integration.as_mut().unwrap();
        r["token"] = json!(token());
        r["verification"] = json!({"status":"running","command":suite.label()});
        b.checkpoint();
        if b.storage_error.is_some() {
            b.delivering = false;
            b.integration.as_mut().unwrap()["verification"]["status"] = json!("error");
            return Err("检查点未保存，未执行验收。".into());
        }
        drop(b);
        let task = async move {
            let started = Instant::now();
            let job = tokio::spawn(run(target, suite));
            let (status, code, log) = match job.await {
                Ok(Ok(outcome)) => outcome,
                Ok(Err(e)) => ("error", None, e),
                Err(_) => ("error", None, "验收中断，请检查集成目录。".into()),
            };
            let mut b = shared.lock().unwrap();
            b.delivering = false;
            b.test_log = tail(&log, 2400);
            let r = b.integration.as_mut().unwrap();
            r["verification"] = json!({"status":status,"command":suite.label(),"code":code,"ms":started.elapsed().as_millis() as u64});
            r["token"] = json!(token());
            b.checkpoint();
        };
        self.runtime.spawn(task);
        Ok(json!({"submitted":true}))
    }
}
pub(super) fn token() -> String {
    uuid::Uuid::new_v4().simple().to_string()
}
fn tail(text: &str, limit: usize) -> String {
    let offset = text.ceil_char_boundary(text.len().saturating_sub(limit));
    clip(&text[offset..], limit)
}
async fn validate(target: Target) -> Result<Target, String> {
    tokio::task::spawn_blocking(move || {
        target.validate()?;
        Ok(target)
    })
    .await
    .map_err(|_| "无法核对工作树。")?
}
async fn run(target: Target, suite: Suite) -> Result<Outcome, String> {
    run_with_timeout(target, suite, Duration::from_secs(180)).await
}
async fn run_with_timeout(
    target: Target,
    suite: Suite,
    deadline: Duration,
) -> Result<Outcome, String> {
    let target = validate(target).await?;
    let (status, code, logs) = project_task::run(&target.path, suite, deadline).await?;
    if let Err(e) = validate(target).await {
        return Ok(("changed", code, format!("{logs}\n{e}")));
    }
    Ok((status, code, logs))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs::write;
    #[test]
    #[ignore = "requires local Cargo, npm and Python 3"]
    fn local_suites() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().canonicalize().unwrap();
        git(&root, &["init", "-q"]).unwrap();
        git(
            &root,
            &[
                "-c",
                "user.name=fixture",
                "-c",
                "user.email=test@example.invalid",
                "-c",
                "commit.gpgsign=false",
                "commit",
                "--allow-empty",
                "-qm",
                "base",
            ],
        )
        .unwrap();
        let base = git(&root, &["rev-parse", "HEAD"]).unwrap();
        let path = root.join("isolated");
        git(
            &root,
            &[
                "worktree",
                "add",
                "--quiet",
                "-b",
                "integration",
                "--",
                path.to_str().unwrap(),
                &base,
            ],
        )
        .unwrap();
        write(path.join(".gitignore"), "/target/\n").unwrap();
        write(
            path.join("Cargo.toml"),
            "[package]\nname='flow_test'\nversion='0.1.0'\nedition='2021'\n[lib]\npath='lib.rs'\n",
        )
        .unwrap();
        write(
            path.join("Cargo.lock"),
            "version = 4\n\n[[package]]\nname = \"flow_test\"\nversion = \"0.1.0\"\n",
        )
        .unwrap();
        write(
            path.join("lib.rs"),
            "#[test] fn sample(){assert_eq!(1 + 2, 3);}",
        )
        .unwrap();
        write(path.join("package.json"),r#"{"name":"flow-test","version":"1.0.0","scripts":{"test":"node -e \"console.log('npm-ok')\""}}"#).unwrap();
        let target = || {
            git(&path, &["add", "."]).unwrap();
            Target {
                root: root.clone(),
                path: path.clone(),
                base: base.clone(),
                branch: "integration".into(),
                tree: git(&path, &["write-tree"]).unwrap(),
            }
        };
        let runtime = Node::runtime().unwrap();
        for (suite, sentinel) in [
            (Suite::Cargo, "1 passed"),
            (Suite::Npm, "npm-ok"),
            (Suite::Python, "未发现 Python 测试"),
        ] {
            let (status, _, log) = runtime.block_on(run(target(), suite)).unwrap();
            assert_eq!(
                status,
                if matches!(suite, Suite::Python) {
                    "error"
                } else {
                    "passed"
                },
                "{log}"
            );
            assert!(log.contains(sentinel), "{log}");
        }
        write(path.join("test_slow.py"), "import time\ntime.sleep(20)\n").unwrap();
        let timed = runtime
            .block_on(run_with_timeout(
                target(),
                Suite::Python,
                Duration::from_millis(500),
            ))
            .unwrap();
        assert_eq!(timed.0, "timeout");
        write(
            path.join("test_slow.py"),
            "import pathlib\npathlib.Path('lib.rs').write_text('changed')\n",
        )
        .unwrap();
        let changed = runtime.block_on(run(target(), Suite::Python)).unwrap();
        assert_eq!(changed.0, "changed");
    }
}
