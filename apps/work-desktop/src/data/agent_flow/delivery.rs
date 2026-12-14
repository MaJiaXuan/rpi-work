//! Git delivery is local and consent-bound. Never accept paths, refs or patch
//! bodies from the panel. Rebuild each selected patch after the second review.
use super::*;
use sha2::{Digest, Sha256};
use std::{
    fs,
    io::{Read, Write},
    process::Stdio,
};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Delivery {
    id: String,
    #[serde(skip)]
    seq: Option<u64>,
    operation: Action,
    #[serde(default)]
    selection: Vec<Choice>,
}
#[derive(Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
enum Action {
    Inspect,
    Integrate,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Choice {
    index: usize,
    attempt: u32,
    digest: String,
}

struct Source {
    index: usize,
    attempt: u32,
    path: PathBuf,
    branch: String,
    role: String,
}
struct Checkout {
    id: String,
    base: String,
    root: PathBuf,
    dir: PathBuf,
    sources: Vec<Source>,
}
struct Patch {
    choice: Choice,
    bytes: Vec<u8>,
    files: Vec<String>,
    check: String,
}

impl Delivery {
    pub(crate) fn parse(args: Value) -> Result<Self, String> {
        let r: Self = serde_json::from_value(args).map_err(|e| e.to_string())?;
        if (r.operation == Action::Inspect) != r.selection.is_empty()
            || r.selection.len() > 8
            || r.selection.windows(2).any(|p| p[0].index >= p[1].index)
            || r.selection.iter().any(|c| {
                c.index >= 8
                    || c.digest.len() != 64
                    || !c.digest.bytes().all(|v| v.is_ascii_hexdigit())
            })
        {
            return Err("请按顺序选择已审阅的成员。".into());
        }
        Ok(r)
    }
    fn checkout(&self, b: &Batch, root: &str) -> Result<Checkout, String> {
        if b.id != self.id
            || b.root != Path::new(root)
            || b.checking
            || b.scheduling
            || b.automating()
            || b.room_busy
            || b.delivering
            || (self.operation == Action::Integrate && b.coordinator.busy)
            || b.base.is_empty()
            || b.workers.iter().any(|w| !w.state.terminal() || w.pending)
        {
            return Err("请等批次结束后再检查交付。".into());
        }
        let mut sources = Vec::new();
        for (index, w) in b.workers.iter().enumerate() {
            if w.state != State::Done {
                continue;
            }
            if self.operation == Action::Integrate
                && !self.selection.iter().any(|c| {
                    c.index == index
                        && c.attempt == w.attempt
                        && b.reviewed.get(index) == Some(&c.digest)
                })
            {
                continue;
            }
            let path = b.dir.join(format!("worker-{}", index + 1));
            if Path::new(&w.path) != path
                || w.branch != format!("rpi-agent-flow/{}/{}", b.id, index + 1)
            {
                return Err("工作树绑定已改变。".into());
            }
            sources.push(Source {
                index,
                attempt: w.attempt,
                path,
                branch: w.branch.clone(),
                role: w.role.clone(),
            });
        }
        if sources.is_empty()
            || (self.operation == Action::Integrate && sources.len() != self.selection.len())
        {
            return Err("没有可用的已完成任务，或审阅已过期。".into());
        }
        Ok(Checkout {
            id: b.id.clone(),
            root: b.root.clone(),
            base: b.base.clone(),
            dir: b.dir.clone(),
            sources,
        })
    }
}
impl Node {
    pub(crate) fn delivery_review(
        &self,
        owner: &Owner,
        req: &mut Delivery,
        root: &str,
    ) -> Result<(&'static str, String, &'static str), String> {
        let shared = self.flows.find(owner).ok_or("批次不可用。")?;
        let b = shared.lock().map_err(|_| "批次不可用。")?;
        let checkout = req.checkout(&b, root)?;
        let list = checkout
            .sources
            .iter()
            .map(|s| format!("#{} {} · 第 {} 次", s.index + 1, s.role, s.attempt))
            .collect::<Vec<_>>()
            .join("\n");
        let detail = format!("{root}\n基准 {}\n{list}", checkout.base);
        req.seq = Some(b.seq);
        if req.operation == Action::Inspect {
            Ok((
                "允许面板查看 Git 差异？",
                format!(
                    "{detail}\n\n将这些工作树相对批次基准的文件名和代码差异交给本机面板，包括未忽略的新文件。代码可能包含敏感信息。不会发送给模型。"
                ),
                "查看差异",
            ))
        } else {
            Ok((
                "在独立分支试合并？",
                format!(
                    "{detail}\n\n创建额外工作树，按编号顺序应用所选成员的整份差异并暂存。遇到冲突会停止并保留现场。不提交、不推送，不修改原目录或成员工作树。"
                ),
                "创建并试合并",
            ))
        }
    }
    pub(crate) fn deliver(
        &self,
        owner: &Owner,
        req: Delivery,
        root: &str,
    ) -> Result<tokio::task::JoinHandle<Result<Value, String>>, String> {
        let registry = self.flows.0.lock().map_err(|_| "批次不可用。")?;
        let shared = registry
            .iter()
            .find(|s| s.lock().is_ok_and(|b| b.owner == *owner))
            .ok_or("批次不可用。")?
            .clone();
        let checkout = {
            let mut b = shared.lock().map_err(|_| "批次不可用。")?;
            let checkout = req.checkout(&b, root)?;
            if req.seq != Some(b.seq) {
                return Err("批次已改变，请重新查看。".into());
            }
            b.delivering = true;
            checkout
        };
        Ok(self.runtime.spawn_blocking(move || {
            let result = std::panic::catch_unwind(|| checkout.run(&req))
                .unwrap_or_else(|_| Err("Git 操作中断，请核对工作树。".into()));
            let mut b = shared.lock().map_err(|_| "批次不可用。")?;
            b.delivering = false;
            if let Ok(value) = &result {
                if req.operation == Action::Inspect {
                    b.reviewed = vec![String::new(); b.workers.len()];
                    for row in value["items"].as_array().unwrap() {
                        if let (Some(i), Some(digest)) =
                            (row["index"].as_u64(), row["digest"].as_str())
                        {
                            b.reviewed[i as usize] = digest.into();
                        }
                    }
                } else {
                    b.reviewed.clear();
                    b.test_log.clear();
                    b.integration = Some(value.clone());
                    b.checkpoint();
                }
            }
            result
        }))
    }
}

fn sensitive(name: &str) -> bool {
    name.split('/').any(|part| {
        let p = part.to_ascii_lowercase();
        matches!(
            p.as_str(),
            ".git"
                | ".rpi"
                | ".deploy"
                | ".ssh"
                | ".npmrc"
                | ".netrc"
                | "id_rsa"
                | "id_ed25519"
                | "credentials.json"
        ) || p.starts_with(".env")
            || p.ends_with(".key")
            || p.ends_with(".pem")
            || p.ends_with(".p12")
    })
}
fn output(root: &Path, args: &[&str], allowed: &[i32], limit: usize) -> Result<Vec<u8>, String> {
    let mut child = git_command(root)
        .args([
            "--literal-pathspecs",
            "-c",
            "core.fsmonitor=false",
            "-c",
            "color.ui=false",
        ])
        .args(args)
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .env("GIT_OPTIONAL_LOCKS", "0")
        .spawn()
        .map_err(|e| e.to_string())?;
    let mut data = Vec::new();
    let result = child
        .stdout
        .take()
        .unwrap()
        .take(limit as u64 + 1)
        .read_to_end(&mut data);
    if data.len() > limit || result.is_err() {
        let _ = child.kill();
        let _ = child.wait();
        return Err("差异过大或读取失败，请在工作树内检查。".into());
    }
    if !child
        .wait()
        .map_err(|e| e.to_string())?
        .code()
        .is_some_and(|status| allowed.contains(&status))
    {
        return Err("Git 无法读取这份差异。".into());
    }
    Ok(data)
}
fn check(path: &Path, base: &str) -> Result<String, String> {
    let data = output(
        path,
        &[
            "diff",
            "--no-ext-diff",
            "--no-textconv",
            "--check",
            base,
            "--",
        ],
        &[0, 2],
        16384,
    )?;
    // Never copy source lines from `git diff --check` into a saved receipt.
    Ok(if data.is_empty() {
        String::new()
    } else {
        "Git 检查发现空白问题或冲突标记。".into()
    })
}
impl Checkout {
    fn patch(&self, s: &Source) -> Result<Patch, String> {
        let path = &s.path;
        let common = ["rev-parse", "--path-format=absolute", "--git-common-dir"];
        if path.canonicalize().ok().as_ref() != Some(path)
            || git(path, &common)? != git(&self.root, &common)?
            || git(path, &["branch", "--show-current"])? != s.branch
            || !git(path, &["ls-files", "-u"])?.is_empty()
        {
            return Err("分支或工作树变更，或仍有冲突。".into());
        }
        let mut files = vec![];
        let mut bytes = vec![];
        let mut warnings = Vec::new();
        for (fresh, args) in [
            (
                false,
                vec![
                    "diff",
                    "--no-ext-diff",
                    "--no-textconv",
                    "--no-renames",
                    "--name-only",
                    "-z",
                    &self.base,
                    "--",
                ],
            ),
            (
                true,
                vec!["ls-files", "--others", "--exclude-standard", "-z"],
            ),
        ] {
            let data = output(path, &args, &[0], 16384)?;
            for file in std::str::from_utf8(&data)
                .map_err(|_| "文件名编码不支持。")?
                .split_terminator('\0')
            {
                if file.starts_with(".rpi/") {
                    continue;
                }
                if sensitive(file)
                    || file.contains(char::is_control)
                    || !Path::new(file)
                        .components()
                        .all(|p| matches!(p, std::path::Component::Normal(_)))
                {
                    return Err("包含敏感路径或不支持的文件名，已跳过此成员。".into());
                }
                if files.len() >= 64 || files.iter().any(|f| f == file) {
                    return Err("文件超过 64 项或存在重叠路径。".into());
                }
                let target = path.join(file);
                if let Ok(meta) = fs::symlink_metadata(&target) {
                    if !meta.is_file()
                        || meta.len() > 4 * 1024 * 1024
                        || target.canonicalize().ok().as_ref() != Some(&target)
                    {
                        return Err("含链接、子模块或大文件，请在原工作树核对。".into());
                    }
                } else if fresh {
                    return Err("新文件已改变，请重新检查。".into());
                }
                let mut diff = vec![
                    "diff",
                    "--no-ext-diff",
                    "--no-textconv",
                    "--no-color",
                    "--full-index",
                    "--no-renames",
                    "--src-prefix=a/",
                    "--dst-prefix=b/",
                ];
                if fresh {
                    diff.extend(["--no-index", "--", "/dev/null", file]);
                } else {
                    diff.extend([&self.base, "--", file]);
                }
                let raw = output(
                    path,
                    &diff,
                    if fresh { &[1] } else { &[0] },
                    1024 * 1024 - bytes.len(),
                )?;
                let text = std::str::from_utf8(&raw).map_err(|_| "只支持 UTF-8 文本差异。")?;
                if text.lines().any(|l| {
                    l.starts_with("Binary files ")
                        || l.starts_with("new file mode 160000")
                        || l.starts_with("deleted file mode 160000")
                        || l.starts_with("new file mode 120000")
                        || l.starts_with("deleted file mode 120000")
                        || l.starts_with("index ") && l.ends_with(" 160000")
                }) {
                    return Err("含二进制文件、子模块或链接，请在原工作树检查。".into());
                }
                if fresh
                    && !output(
                        path,
                        &[
                            "diff",
                            "--no-index",
                            "--no-ext-diff",
                            "--no-textconv",
                            "--check",
                            "--",
                            "/dev/null",
                            file,
                        ],
                        &[0, 1, 2, 3],
                        16384,
                    )?
                    .is_empty()
                {
                    warnings.push(format!("{file} 存在空白问题或冲突标记"));
                }
                files.push(file.to_owned());
                bytes.extend(raw);
            }
        }
        let warning = check(path, &self.base)?;
        if !warning.is_empty() {
            warnings.push(warning);
        }
        let digest = format!("{:x}", Sha256::digest(&bytes));
        Ok(Patch {
            choice: Choice {
                index: s.index,
                attempt: s.attempt,
                digest,
            },
            bytes,
            files,
            check: clip(&warnings.join("\n"), 512),
        })
    }
    fn run(&self, req: &Delivery) -> Result<Value, String> {
        if self.dir.canonicalize().ok().as_ref() != Some(&self.dir)
            || self.dir.parent()
                != self
                    .root
                    .canonicalize()
                    .map_err(|e| e.to_string())?
                    .parent()
        {
            return Err("工作树目录已改变。".into());
        }
        if req.operation == Action::Inspect {
            let mut items = vec![];
            let budget = 56000 / self.sources.len();
            for s in &self.sources {
                let item = match self.patch(s) {
                    Ok(p) => {
                        let mut row = json!({"index":s.index,"attempt":s.attempt,"files":p.files,"check":p.check,"patch":String::from_utf8_lossy(&p.bytes)});
                        if row.to_string().len() + 100 > budget {
                            row["patch"] =
                                json!(clip(row["patch"].as_str().unwrap_or_default(), budget / 4));
                            row["truncated"] = json!(true);
                        } else if !p.bytes.is_empty() {
                            row["digest"] = json!(p.choice.digest);
                        }
                        if row.to_string().len() > budget {
                            json!({"index":s.index,"error":"文件列表过大，请在原工作树检查。"})
                        } else {
                            row
                        }
                    }
                    Err(e) => json!({"index":s.index,"error":clip(&e,400)}),
                };
                items.push(item);
            }
            return Ok(json!({"items":items}));
        }
        let mut patches = vec![];
        for (s, c) in self.sources.iter().zip(&req.selection) {
            let p = self.patch(s)?;
            if p.choice.digest != c.digest || p.bytes.is_empty() {
                return Err(format!(
                    "#{} 内容已改变，未创建集成分支，请重新审阅。",
                    s.index + 1
                ));
            }
            patches.push(p);
        }
        let suffix = uuid::Uuid::new_v4().simple().to_string();
        let branch = format!("rpi-agent-flow/{}/integration-{suffix}", self.id);
        let path = self.dir.join(format!("integration-{suffix}"));
        let target = path.to_str().ok_or("集成路径无效。")?;
        git(
            &self.root,
            &[
                "worktree", "add", "--quiet", "-b", &branch, "--", target, &self.base,
            ],
        )?;
        let mut applied = vec![];
        let mut error = None;
        for p in &patches {
            let result = apply(&path, &p.bytes);
            if result.is_err() {
                error = Some(format!(
                    "#{} 补丁冲突或应用失败，已停止。请检查集成工作树。",
                    p.choice.index + 1
                ));
                break;
            }
            applied.push(p.choice.index + 1);
        }
        let warnings = check(&path, &self.base).unwrap_or_else(|_| "未完成 Git 空白检查。".into());
        let tree = git(&path, &["write-tree"]).ok();
        Ok(
            json!({"path":target,"branch":branch,"applied":applied,"error":error,"check":warnings,"tree":tree,"token":verification::token()}),
        )
    }
}
fn apply(path: &Path, bytes: &[u8]) -> Result<(), String> {
    let mut input = tempfile::NamedTempFile::new().map_err(|e| e.to_string())?;
    input.write_all(bytes).map_err(|e| e.to_string())?;
    let file = input.path().to_str().ok_or("临时路径无效。")?;
    git(
        path,
        &[
            "apply",
            "--check",
            "--index",
            "--whitespace=nowarn",
            "--",
            file,
        ],
    )?;
    git(
        path,
        &["apply", "--index", "--whitespace=nowarn", "--", file],
    )?;
    Ok(())
}
