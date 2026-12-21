//! Docker container update planning, safe Compose/recreate execution,
//! automatic rollback on failure, and update session recording.

use super::{
    Check, Compose, Container, CreateSpec, INSPECT_TIMEOUT, ImageRef, Method, Raw, create_spec,
    docker, inspect_array, run,
};
use crate::{
    process::{self, find, redact},
    state::{Log, Outcome, Store, Transaction, now},
};
use anyhow::{Context, Result, anyhow, bail};
use serde::Serialize;
use serde_json::Value;
use std::{
    sync::{
        LazyLock,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::{Duration, Instant},
};

/// One update step, shown in previews and run in order.
#[derive(Clone, Debug)]
pub struct Step {
    #[allow(dead_code)]
    pub label: &'static str,
    pub command: Vec<String>,
}

/// The commands an update will run, for the confirmation preview.
pub fn plan(container: &Container, raw: &Raw) -> Result<Vec<Step>> {
    if let Some(blocker) = &container.blocker {
        bail!("{blocker}");
    }
    let reference = container
        .reference()
        .context("Không đọc được tên image của container")?;
    match &container.compose {
        Some(compose) => {
            let prefix = compose_prefix(compose)?;
            Ok(vec![
                Step {
                    label: "pull",
                    command: [prefix.as_slice(), &["pull".into(), compose.service.clone()]]
                        .concat(),
                },
                Step {
                    label: "up",
                    command: [
                        prefix.as_slice(),
                        &[
                            "up".into(),
                            "-d".into(),
                            "--no-deps".into(),
                            compose.service.clone(),
                        ],
                    ]
                    .concat(),
                },
            ])
        }
        None => {
            let value = raw
                .containers
                .get(&container.id)
                .context("Thiếu dữ liệu inspect của container")?;
            let image = raw
                .images
                .get(&container.image_id)
                .context("Thiếu dữ liệu inspect của image")?;
            let spec = create_spec(value, image).map_err(|error| anyhow!(error))?;
            let backup = backup_name(&container.name);
            let mut steps = vec![Step {
                label: "pull",
                command: docker(&["pull", &reference.display()]),
            }];
            if container.running() {
                steps.push(Step {
                    label: "stop",
                    command: docker(&[
                        "stop",
                        "-t",
                        &spec.stop_timeout.to_string(),
                        &container.name,
                    ]),
                });
            }
            steps.push(Step {
                label: "rename",
                command: docker(&["rename", &container.name, &backup]),
            });
            steps.push(Step {
                label: "create",
                command: spec.create.clone(),
            });
            steps.extend(spec.connect.iter().map(|command| Step {
                label: "network",
                command: command.clone(),
            }));
            if container.running() {
                steps.push(Step {
                    label: "start",
                    command: docker(&["start", &container.name]),
                });
            }
            steps.push(Step {
                label: "cleanup",
                command: docker(&["rm", &backup]),
            });
            Ok(steps)
        }
    }
}

/// Commands shown before an update. Demo containers get a representative
/// plan because there is no `docker inspect` data behind them.
pub fn preview(container: &Container, raw: &Raw, demo: bool) -> Result<Vec<String>, String> {
    if let Some(blocker) = &container.blocker {
        return Err(blocker.clone());
    }
    if !demo {
        return plan(container, raw)
            .map(|steps| {
                steps
                    .iter()
                    .map(|step| display_command(&step.command))
                    .collect()
            })
            .map_err(|error| redact(&format!("{error:#}")));
    }
    let name = &container.name;
    let image = container
        .reference()
        .map_or_else(|| container.image.clone(), |image| image.display());
    Ok(match &container.compose {
        Some(compose) => {
            let prefix = format!(
                "docker compose -p {} --project-directory {} -f {}",
                compose.project,
                compose.working_dir.as_deref().unwrap_or("."),
                compose.config_files.join(" -f ")
            );
            vec![
                format!("{prefix} pull {}", compose.service),
                format!("{prefix} up -d --no-deps {}", compose.service),
            ]
        }
        None => vec![
            format!("docker pull {image}"),
            format!("docker stop -t 10 {name}"),
            format!("docker rename {name} {}", backup_name(name)),
            format!(
                "docker create --name {name} --publish 443:443/tcp --restart unless-stopped {image}"
            ),
            format!("docker start {name}"),
            format!("docker rm {}", backup_name(name)),
        ],
    })
}

fn backup_name(name: &str) -> String {
    format!("{name}-deguenv-backup")
}

fn compose_prefix(compose: &Compose) -> Result<Vec<String>> {
    static COMPOSE: LazyLock<Option<Vec<String>>> = LazyLock::new(|| {
        let cancel = AtomicBool::new(false);
        if find("docker").is_some()
            && run(
                &docker(&["compose", "version"]),
                Duration::from_secs(15),
                &cancel,
            )
            .is_ok_and(|output| output.code == Some(0))
        {
            Some(docker(&["compose"]))
        } else if find("docker-compose").is_some() {
            Some(vec!["docker-compose".into()])
        } else {
            None
        }
    });
    let mut command = COMPOSE
        .clone()
        .context("Không tìm thấy Docker Compose (docker compose hoặc docker-compose)")?;
    command.extend(["-p".into(), compose.project.clone()]);
    if let Some(dir) = &compose.working_dir {
        command.extend(["--project-directory".into(), dir.clone()]);
    }
    for file in &compose.config_files {
        command.extend(["-f".into(), file.clone()]);
    }
    Ok(command)
}

/// Shows a command with environment values hidden.
pub fn display_command(command: &[String]) -> String {
    let mut hide_next = false;
    let parts: Vec<String> = command
        .iter()
        .map(|arg| {
            let shown = if hide_next {
                match arg.split_once('=') {
                    Some((key, _)) => format!("{}=•••", redact(key)),
                    None => redact(arg),
                }
            } else {
                redact(arg)
            };
            hide_next = matches!(arg.as_str(), "-e" | "--env");
            if shown.is_empty() || shown.contains(char::is_whitespace) || shown.contains('"') {
                format!("\"{}\"", shown.replace('"', "\\\""))
            } else {
                shown
            }
        })
        .collect();
    parts.join(" ")
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Updated {
    pub before: String,
    pub after: String,
    /// The update found nothing newer once it pulled.
    pub unchanged: bool,
}

#[derive(Clone, Copy)]
pub struct Updater<'a> {
    pub store: Option<&'a Store>,
    pub timeout: Duration,
    pub cancel: &'a AtomicBool,
    pub demo: bool,
    pub dry_run: bool,
}

impl Updater<'_> {
    /// Updates one container. `report(step, line)` receives progress.
    pub fn update(&self, container: &Container, report: &dyn Fn(&str, &str)) -> Result<Updated> {
        if self.demo || self.dry_run {
            return self.simulate(container, report);
        }
        if let Some(blocker) = &container.blocker {
            bail!("{blocker}");
        }
        let _lock = match self.store {
            Some(store) => {
                let key = format!("docker:{}", container.name);
                Some(store.lock(&key)?.with_context(|| {
                    format!(
                        "Container {} đang được cập nhật bởi một phiên DeguEnv khác.",
                        container.name
                    )
                })?)
            }
            None => None,
        };
        let reference = container
            .reference()
            .context("Không đọc được tên image của container")?;
        match &container.compose {
            Some(compose) => self.compose(container, compose, report),
            None => self.recreate(container, &reference, report),
        }
    }

    fn simulate(&self, container: &Container, report: &dyn Fn(&str, &str)) -> Result<Updated> {
        let steps: &[&str] = if container.compose.is_some() {
            &["pull", "up"]
        } else if container.running() {
            &[
                "pull", "stop", "rename", "create", "start", "verify", "cleanup",
            ]
        } else {
            &["pull", "rename", "create", "cleanup"]
        };
        for step in steps {
            if self.cancel.load(Ordering::Relaxed) {
                bail!("Đã hủy");
            }
            report(
                step,
                if self.dry_run {
                    "dry-run: bỏ qua lệnh"
                } else {
                    "mô phỏng"
                },
            );
            if self.demo {
                thread::sleep(Duration::from_millis(220));
            }
        }
        Ok(Updated {
            before: short_image(&container.image_id),
            after: match &container.check {
                Check::Available { remote } => short_digest(remote),
                _ => short_image(&container.image_id),
            },
            unchanged: false,
        })
    }

    fn exec(&self, step: &str, command: &[String], report: &dyn Fn(&str, &str)) -> Result<String> {
        if self.cancel.load(Ordering::Relaxed) {
            bail!("Đã hủy");
        }
        report(step, &format!("$ {}", display_command(command)));
        let output = process::run(command, self.timeout, self.cancel, None, |_, line| {
            let line = line.trim();
            if !line.is_empty() {
                report(step, &redact(line));
            }
        })?;
        Ok(output.checked()?.trim().to_owned())
    }

    fn inspect(&self, target: &str) -> Result<Value> {
        let output = run(
            &docker(&["container", "inspect", target]),
            INSPECT_TIMEOUT,
            self.cancel,
        )?;
        inspect_array(&output)?
            .into_iter()
            .next()
            .context("Không tìm thấy container")
    }

    fn compose(
        &self,
        container: &Container,
        compose: &Compose,
        report: &dyn Fn(&str, &str),
    ) -> Result<Updated> {
        let prefix = compose_prefix(compose)?;
        let before = container.image_id.clone();
        self.exec(
            "pull",
            &[prefix.as_slice(), &["pull".into(), compose.service.clone()]].concat(),
            report,
        )?;
        self.exec(
            "up",
            &[
                prefix.as_slice(),
                &[
                    "up".into(),
                    "-d".into(),
                    "--no-deps".into(),
                    compose.service.clone(),
                ],
            ]
            .concat(),
            report,
        )?;
        let after = self
            .inspect(&container.name)
            .or_else(|_| {
                let ps_cmd = [
                    prefix.as_slice(),
                    &["ps".into(), "-q".into(), compose.service.clone()],
                ]
                .concat();
                let out = run(&ps_cmd, INSPECT_TIMEOUT, self.cancel)?;
                let id = out
                    .checked()?
                    .lines()
                    .map(str::trim)
                    .find(|line| !line.is_empty())
                    .context("Không tìm thấy container service sau compose up")?
                    .to_owned();
                self.inspect(&id)
            })
            .ok()
            .and_then(|value| {
                value
                    .get("Image")
                    .and_then(Value::as_str)
                    .map(str::to_owned)
            })
            .unwrap_or_else(|| before.clone());
        report("verify", "compose up hoàn tất");
        Ok(Updated {
            unchanged: after == before,
            before: short_image(&before),
            after: short_image(&after),
        })
    }

    fn recreate(
        &self,
        container: &Container,
        reference: &ImageRef,
        report: &dyn Fn(&str, &str),
    ) -> Result<Updated> {
        // Build the plan from fresh data, never from the snapshot on screen.
        let value = self.inspect(&container.id)?;
        let old_image = value
            .get("Image")
            .and_then(Value::as_str)
            .context("Container không có image ID")?
            .to_owned();
        let image = run(
            &docker(&["image", "inspect", &old_image]),
            INSPECT_TIMEOUT,
            self.cancel,
        )
        .and_then(|output| inspect_array(&output))?
        .into_iter()
        .next()
        .context("Không tìm thấy image của container")?;
        let spec = create_spec(&value, &image).map_err(|error| anyhow!(error))?;
        let name = value
            .get("Name")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .trim_start_matches('/')
            .to_owned();
        let running = value
            .pointer("/State/Running")
            .and_then(Value::as_bool)
            .unwrap_or(false);

        let pulled_ref = reference.display();
        self.exec("pull", &docker(&["pull", &pulled_ref]), report)?;
        let new_image = run(
            &docker(&["image", "inspect", "--format", "{{.Id}}", &pulled_ref]),
            INSPECT_TIMEOUT,
            self.cancel,
        )?
        .checked()?
        .trim()
        .to_owned();
        if new_image == old_image {
            report(
                "verify",
                "Image đã là bản mới nhất; không cần tạo lại container.",
            );
            return Ok(Updated {
                before: short_image(&old_image),
                after: short_image(&new_image),
                unchanged: true,
            });
        }

        let backup = backup_name(&name);
        if run(
            &docker(&["container", "inspect", "--format", "{{.Id}}", &backup]),
            INSPECT_TIMEOUT,
            self.cancel,
        )
        .is_ok_and(|output| output.code == Some(0))
        {
            bail!(
                "Container dự phòng {backup} đã tồn tại từ lần chạy trước; hãy kiểm tra hoặc xóa nó trước khi cập nhật."
            );
        }
        if running {
            self.exec(
                "stop",
                &docker(&["stop", "-t", &spec.stop_timeout.to_string(), &name]),
                report,
            )?;
        }
        if let Err(error) = self.exec("rename", &docker(&["rename", &name, &backup]), report) {
            if running {
                let _ = self.restore_start(&name, report);
            }
            return Err(error);
        }
        let result = self.start_new(&spec, &name, running, report);
        match result {
            Ok(()) => {
                if let Err(error) = self.exec("cleanup", &docker(&["rm", &backup]), report) {
                    report(
                        "cleanup",
                        &format!("Không xóa được container dự phòng {backup}: {error:#}"),
                    );
                }
                Ok(Updated {
                    before: short_image(&old_image),
                    after: short_image(&new_image),
                    unchanged: false,
                })
            }
            Err(error) => {
                report(
                    "rollback",
                    &format!("Lỗi: {error:#}. Đang khôi phục container cũ…"),
                );
                let restored = self.rollback(&name, &backup, running, report);
                match restored {
                    Ok(()) => Err(error.context("Đã khôi phục container cũ")),
                    Err(rollback) => Err(error.context(format!(
                        "KHÔNG khôi phục được container cũ ({rollback:#}); bản dự phòng: {backup}"
                    ))),
                }
            }
        }
    }

    fn start_new(
        &self,
        spec: &CreateSpec,
        name: &str,
        running: bool,
        report: &dyn Fn(&str, &str),
    ) -> Result<()> {
        self.exec("create", &spec.create, report)?;
        for command in &spec.connect {
            self.exec("network", command, report)?;
        }
        if running {
            self.exec("start", &docker(&["start", name]), report)?;
            self.verify(name, spec.health_timeout, report)?;
        }
        Ok(())
    }

    /// Waits until the new container is up (and healthy, when it has a
    /// healthcheck) and stays up.
    fn verify(
        &self,
        name: &str,
        health_timeout: Duration,
        report: &dyn Fn(&str, &str),
    ) -> Result<()> {
        let started = Instant::now();
        let settle = Duration::from_secs(5);
        loop {
            if self.cancel.load(Ordering::Relaxed) {
                bail!("Đã hủy");
            }
            let value = self.inspect(name)?;
            let state = |key: &str| value.pointer(&format!("/State/{key}")).cloned();
            let running = state("Running").and_then(|v| v.as_bool()).unwrap_or(false);
            let restarting = state("Restarting")
                .and_then(|v| v.as_bool())
                .unwrap_or(false);
            let restarts = value
                .get("RestartCount")
                .and_then(Value::as_u64)
                .unwrap_or(0);
            let health = value
                .pointer("/State/Health/Status")
                .and_then(Value::as_str)
                .map(str::to_owned);
            if !running || restarting || restarts > 0 {
                let code = state("ExitCode")
                    .and_then(|v| v.as_i64())
                    .unwrap_or_default();
                let error = state("Error")
                    .and_then(|v| v.as_str().map(str::to_owned))
                    .filter(|e| !e.is_empty())
                    .map(|e| format!(" · {}", redact(&e)))
                    .unwrap_or_default();
                bail!("Container mới không chạy ổn định (exit {code}{error})");
            }
            match health.as_deref() {
                Some("unhealthy") => bail!("Container mới báo unhealthy"),
                Some("healthy") if started.elapsed() >= Duration::from_secs(1) => {
                    report("verify", "healthy");
                    return Ok(());
                }
                Some(_) if started.elapsed() > health_timeout => {
                    bail!(
                        "Hết thời gian chờ healthcheck ({}s)",
                        health_timeout.as_secs()
                    )
                }
                None if started.elapsed() >= settle => {
                    report("verify", "Container mới đang chạy ổn định");
                    return Ok(());
                }
                _ => thread::sleep(Duration::from_millis(500)),
            }
        }
    }

    fn rollback(
        &self,
        name: &str,
        backup: &str,
        running: bool,
        report: &dyn Fn(&str, &str),
    ) -> Result<()> {
        // Rollback must run even after a cancel request.
        let never = AtomicBool::new(false);
        let rollback = Updater {
            cancel: &never,
            ..*self
        };
        let exists = |target: &str| {
            run(
                &docker(&["container", "inspect", "--format", "{{.Id}}", target]),
                INSPECT_TIMEOUT,
                &never,
            )
            .is_ok_and(|output| output.code == Some(0))
        };
        if exists(name) {
            rollback.exec("rollback", &docker(&["rm", "-f", name]), report)?;
        }
        rollback.exec("rollback", &docker(&["rename", backup, name]), report)?;
        if running {
            rollback.exec("rollback", &docker(&["start", name]), report)?;
        }
        report("rollback", "Đã khôi phục container cũ");
        Ok(())
    }

    fn restore_start(&self, name: &str, report: &dyn Fn(&str, &str)) -> Result<String> {
        let never = AtomicBool::new(false);
        let rollback = Updater {
            cancel: &never,
            ..*self
        };
        rollback.exec("rollback", &docker(&["start", name]), report)
    }
}

pub fn short_image(id: &str) -> String {
    let id = id.strip_prefix("sha256:").unwrap_or(id);
    id.chars().take(12).collect()
}

pub fn short_digest(digest: &str) -> String {
    let (algorithm, hex) = digest.split_once(':').unwrap_or(("", digest));
    let short: String = hex.chars().take(12).collect();
    if algorithm.is_empty() {
        short
    } else {
        format!("{algorithm}:{short}")
    }
}

/// Collects update results into a history session, like tool updates.
pub struct Session {
    inner: crate::state::Session,
}

impl Session {
    pub fn start(log: &Log, demo: bool, dry_run: bool) -> Self {
        Self {
            inner: crate::state::Session {
                id: log.id.clone(),
                kind: "docker".into(),
                started_at: now(),
                finished_at: None,
                status: Outcome::Running,
                dry_run,
                demo,
                log_dir: log.directory.to_string_lossy().into_owned(),
                tools: Vec::new(),
            },
        }
    }

    pub fn record(&mut self, container: &Container, result: &Result<Updated>) {
        let (status, after, error) = match result {
            Ok(updated) if self.inner.dry_run => {
                (Outcome::DryRun, Some(updated.after.clone()), None)
            }
            Ok(updated) if updated.unchanged => {
                (Outcome::Unchanged, Some(updated.after.clone()), None)
            }
            Ok(updated) => (Outcome::Updated, Some(updated.after.clone()), None),
            Err(error) => {
                let text = redact(&format!("{error:#}"));
                let status = if text.contains("Đã hủy") {
                    Outcome::Cancelled
                } else {
                    Outcome::Failed
                };
                (status, None, Some(text))
            }
        };
        let finished = now();
        self.inner.tools.push(Transaction {
            id: format!("{}-{}", self.inner.id, container.short_id()),
            tool_id: format!("docker:{}", container.name),
            manager: match container.method() {
                Method::Compose => "docker compose".into(),
                Method::Recreate => "docker".into(),
            },
            resource: format!("container:{}", container.name),
            source: container.image.clone(),
            action: "update".into(),
            before: short_image(&container.image_id),
            target: match &container.check {
                Check::Available { remote } => Some(short_digest(remote)),
                _ => None,
            },
            after,
            status,
            step: if error.is_some() {
                "failed".into()
            } else {
                "done".into()
            },
            error,
            started_at: finished.clone(),
            finished_at: Some(finished),
            php: None,
        });
    }

    pub fn finish(mut self, store: &Store) -> Result<crate::state::Session> {
        let tools = &self.inner.tools;
        self.inner.status = if tools.iter().any(|t| t.status == Outcome::Failed) {
            Outcome::Failed
        } else if tools.iter().any(|t| t.status == Outcome::Cancelled) {
            Outcome::Cancelled
        } else if self.inner.dry_run {
            Outcome::DryRun
        } else if tools.iter().any(|t| t.status == Outcome::Updated) {
            Outcome::Updated
        } else {
            Outcome::Unchanged
        };
        self.inner.finished_at = Some(now());
        if !self.inner.tools.is_empty() {
            store.save(&self.inner)?;
        }
        Ok(self.inner)
    }
}
