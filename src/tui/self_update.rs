//! Version check and update of DeguEnv itself, shown in the About tab.

use super::{Dashboard, Message};
use crate::{
    process::redact,
    selfupdate::{self, Event, Install, Updater},
    state::{Log, Outcome, Session},
};
use anyhow::Result;
use crossterm::event::KeyCode;
use std::{
    collections::VecDeque,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    thread::{self, JoinHandle},
    time::Instant,
};

pub(super) enum SelfMessage {
    Checked(Result<String, String>),
    Progress(Event),
    Done(Result<Session, String>),
}

pub(super) struct Run {
    cancel: Arc<AtomicBool>,
    handle: Option<JoinHandle<()>>,
    pub started: Instant,
    pub step: &'static str,
    pub percent: Option<u16>,
}

#[derive(Default)]
pub(super) struct SelfUpdate {
    /// How this copy was installed; unknown until the first check.
    pub install: Option<Install>,
    /// Why DeguEnv cannot update itself, from the last successful check.
    pub blocker: Option<String>,
    pub checking: bool,
    pub latest: Option<String>,
    pub error: Option<String>,
    /// The update dialog is open.
    pub confirm: bool,
    pub run: Option<Run>,
    pub logs: VecDeque<(&'static str, String)>,
    /// The installed version, or why the last update failed.
    pub outcome: Option<Result<String, String>>,
}

impl SelfUpdate {
    /// The newer version waiting to be installed.
    pub fn available(&self) -> Option<&str> {
        self.latest
            .as_deref()
            .filter(|latest| selfupdate::newer(latest) && !matches!(self.outcome, Some(Ok(_))))
    }

    pub fn busy(&self) -> bool {
        self.checking || self.run.is_some()
    }

    /// Waits for an update that is still running.
    pub fn shutdown(&mut self) {
        if let Some(handle) = self.run.as_mut().and_then(|run| run.handle.take()) {
            let _ = handle.join();
        }
    }
}

impl Dashboard {
    /// Asks for the newest version in the background. `live` skips the answer
    /// saved by an earlier start.
    pub(super) fn self_check(&mut self, live: bool) {
        if self.update.busy() {
            return;
        }
        let demo = self.app.args.demo;
        if self.update.install.is_none() {
            self.update.install = if demo {
                Some(Install::demo())
            } else {
                Install::detect().ok()
            };
        }
        let Some(install) = self.update.install.clone() else {
            return;
        };
        self.update.checking = true;
        self.update.error = None;
        let (config, store, sender) = (
            self.app.config.clone(),
            self.app.store.clone(),
            self.sender.clone(),
        );
        let language = self.appearance().language;
        let live = live || self.app.args.no_cache;
        // Not joined on exit: a slow network must not hold up quitting.
        thread::spawn(move || {
            install.clean();
            let updater = Updater {
                install: &install,
                config: &config,
                store: &store,
                language,
                cancel: &AtomicBool::new(false),
                demo,
            };
            let result = updater
                .latest(live)
                .map_err(|error| redact(&format!("{error:#}")));
            let _ = sender.send(Message::SelfUpdate(SelfMessage::Checked(result)));
        });
    }

    pub(super) fn self_message(&mut self, message: SelfMessage) {
        let language = self.appearance().language;
        match message {
            SelfMessage::Checked(result) => {
                self.update.checking = false;
                match result {
                    Ok(latest) => {
                        self.update.blocker = self
                            .update
                            .install
                            .as_ref()
                            .filter(|_| !self.app.args.demo)
                            .and_then(|install| install.blocker(language));
                        self.update.latest = Some(latest);
                        if let Some(latest) = self.update.available().map(str::to_owned) {
                            self.log(
                                "deguenv",
                                "check",
                                &format!(
                                    "DeguEnv {latest} {}",
                                    language.text(
                                        "đã có. Mở Giới thiệu (F6) để cập nhật.",
                                        "is available. Open About (F6) to update."
                                    )
                                ),
                            );
                        }
                    }
                    Err(error) => self.update.error = Some(error),
                }
            }
            SelfMessage::Progress(event) => {
                if let Some(run) = &mut self.update.run {
                    run.step = event.step;
                    run.percent = event.percent;
                }
                let logs = &mut self.update.logs;
                // Download progress updates its own line.
                if event.percent.is_some()
                    && logs.len() > 1
                    && logs.back().is_some_and(|(step, _)| *step == event.step)
                {
                    logs.pop_back();
                }
                if logs.len() >= 200 {
                    logs.pop_front();
                }
                logs.push_back((event.step, event.text));
            }
            SelfMessage::Done(result) => {
                self.update.shutdown();
                self.update.run = None;
                let outcome = result.and_then(|session| {
                    let entry = session.tools.into_iter().next();
                    match entry {
                        Some(entry) if entry.status == Outcome::Updated => {
                            Ok(entry.after.unwrap_or_default())
                        }
                        entry => Err(entry.and_then(|entry| entry.error).unwrap_or_default()),
                    }
                });
                self.status = match &outcome {
                    Ok(version) => format!(
                        "{} {version}. {}",
                        language.text("Đã cập nhật DeguEnv lên", "Updated DeguEnv to"),
                        language.text("Mở lại để dùng bản mới.", "Reopen it to use it.")
                    ),
                    Err(_) => language
                        .text(
                            "Chưa cập nhật được DeguEnv. Xem Giới thiệu (F6).",
                            "DeguEnv was not updated. See About (F6).",
                        )
                        .into(),
                };
                let status = self.status.clone();
                self.log(
                    "deguenv",
                    if outcome.is_ok() { "done" } else { "error" },
                    &status,
                );
                self.update.outcome = Some(outcome);
            }
        }
    }

    pub(super) fn self_key(&mut self, code: KeyCode) -> bool {
        match code {
            KeyCode::Char('r' | 'R') => self.self_check(true),
            KeyCode::Char('u' | 'U') => self.self_request(),
            _ => return false,
        }
        true
    }

    fn self_request(&mut self) {
        if self.update.run.is_some() || self.update.available().is_none() {
            return;
        }
        if self.update.blocker.is_some() {
            // The panel already shows the command to run.
            return;
        }
        if self.task.is_some() && !self.scanning {
            self.update.outcome = Some(Err(self
                .text(
                    "Đang có tác vụ cập nhật công cụ chạy. Hãy đợi xong rồi cập nhật DeguEnv.",
                    "Tool updates are running. Update DeguEnv once they finish.",
                )
                .into()));
            return;
        }
        self.update.confirm = true;
    }

    pub(super) fn self_confirm_key(&mut self, code: KeyCode) {
        match code {
            KeyCode::Enter | KeyCode::Char('y' | 'Y') => {
                self.update.confirm = false;
                self.self_start();
            }
            KeyCode::Esc | KeyCode::Char('n' | 'N' | 'q' | 'Q') => self.update.confirm = false,
            _ => {}
        }
    }

    fn self_start(&mut self) {
        let (Some(install), Some(version)) = (
            self.update.install.clone(),
            self.update.available().map(str::to_owned),
        ) else {
            return;
        };
        self.update.logs.clear();
        self.update.outcome = None;
        self.scroll = 0;
        let cancel = Arc::new(AtomicBool::new(false));
        let thread_cancel = cancel.clone();
        let (config, store, sender) = (
            self.app.config.clone(),
            self.app.store.clone(),
            self.sender.clone(),
        );
        let demo = self.app.args.demo;
        let language = self.appearance().language;
        let handle = thread::spawn(move || {
            let send = |message| {
                let _ = sender.send(Message::SelfUpdate(message));
            };
            let result = Log::new(&store).and_then(|log| {
                Updater {
                    install: &install,
                    config: &config,
                    store: &store,
                    language,
                    cancel: &thread_cancel,
                    demo,
                }
                .run(&version, &log, &|event| {
                    send(SelfMessage::Progress(event));
                })
            });
            send(SelfMessage::Done(
                result.map_err(|error| redact(&format!("{error:#}"))),
            ));
        });
        self.update.run = Some(Run {
            cancel,
            handle: Some(handle),
            started: Instant::now(),
            step: "prepare",
            percent: None,
        });
    }

    /// Stops a download; a package manager that already started finishes first.
    pub(super) fn self_stop(&mut self) {
        if let Some(run) = &self.update.run {
            run.cancel.store(true, Ordering::Relaxed);
            self.status = self
                .text(
                    "Đang dừng hoặc hoàn tất cập nhật DeguEnv…",
                    "Stopping or finishing the DeguEnv update…",
                )
                .into();
        }
    }
}
