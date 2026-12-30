use super::{ARCHIVE_EXTENSIONS, Extension};
use crate::explorer::default_apps::{self, Destination, Environment, LaunchError};
use eframe::egui::Context;
use qingbox_shell::defaults::{Confirmation, Interrupted, Session, cancelled, is_default};
use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc::{self, Receiver, TryRecvError},
    },
    thread,
    time::{Duration, Instant},
};

#[cfg(test)]
mod tests;

pub(super) enum Task {
    Refresh,
    Settings,
    Associate(Vec<Extension>, Confirmation),
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub(super) enum Next {
    #[default]
    Batch,
    Confirm,
    Settings,
}

#[derive(Default, Debug)]
pub(super) struct Feedback {
    pub message: String,
    pub next: Next,
    pub error: bool,
    pub diagnostic: String,
}

pub(super) enum Update {
    Waiting(Extension, usize, usize, Confirmation),
    Finished(Vec<Extension>, Option<Feedback>),
}

pub(super) struct Worker {
    rx: Receiver<Update>,
    stop: Arc<AtomicBool>,
}

impl Drop for Worker {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

impl Worker {
    pub fn start(ctx: &Context, task: Task) -> std::io::Result<Self> {
        let (tx, rx) = mpsc::channel();
        let worker = Self {
            rx,
            stop: Arc::default(),
        };
        let stop = worker.stop.clone();
        let ctx = ctx.clone();
        thread::Builder::new()
            .name("default-apps".into())
            .spawn(move || {
                let send = |msg| {
                    if tx.send(msg).is_ok() {
                        ctx.request_repaint();
                    }
                };
                let start = Instant::now();
                let mut session = Session::default();
                let result = match &task {
                    Task::Refresh => None,
                    Task::Settings => Some(Report::launched(default_apps::open_manual())),
                    Task::Associate(queue, mode) if Environment::current().can_guide() => {
                        Some(run(
                            queue,
                            &stop,
                            is_default,
                            default_apps::open,
                            |ext, index| {
                                send(Update::Waiting(ext, index + 1, queue.len(), *mode));
                                match session.associate(ext, &stop, *mode) {
                                    Ok(()) | Err(Interrupted::Unconfirmed) => verify(
                                        ext,
                                        &stop,
                                        *mode,
                                        session.verification_timeout(),
                                        is_default,
                                    ),
                                    Err(issue) => Err(issue),
                                }
                            },
                        ))
                    }
                    Task::Associate(..) => Some(Report::default()),
                };
                // Use one snapshot for the badges, completion count and retry selection.
                let current: Vec<_> = ARCHIVE_EXTENSIONS
                    .iter()
                    .copied()
                    .filter(|ext| is_default(ext))
                    .collect();
                let feedback = result.map(|report| report.finish(&task, &current, start.elapsed()));
                send(Update::Finished(current, feedback));
            })?;
        Ok(worker)
    }

    pub fn poll(&self) -> Result<Update, TryRecvError> {
        self.rx.try_recv()
    }
}

// Only read the effective handler after the verified picker has closed. A
// delayed manual write gets a short grace period, but dismissal never retries.
fn verify(
    ext: Extension,
    stop: &AtomicBool,
    mode: Confirmation,
    timeout: Duration,
    current: impl Fn(Extension) -> bool,
) -> Result<(), Interrupted> {
    let start = Instant::now();
    let timeout = if mode == Confirmation::InSettings {
        timeout.min(Duration::from_secs(2))
    } else {
        timeout
    };
    let mut delay = Duration::from_millis(150);
    loop {
        if cancelled(stop) {
            return Err(Interrupted::Stopped);
        }
        if current(ext) {
            return Ok(());
        }
        if start.elapsed() >= timeout {
            break;
        }
        let until = (start.elapsed() + delay).min(timeout);
        while start.elapsed() < until {
            if cancelled(stop) {
                return Err(Interrupted::Stopped);
            }
            thread::sleep(
                until
                    .saturating_sub(start.elapsed())
                    .min(Duration::from_millis(75)),
            );
        }
        delay = (delay * 2).min(Duration::from_secs(1));
    }
    Err(if mode == Confirmation::InSettings {
        Interrupted::Stopped
    } else {
        Interrupted::Unconfirmed
    })
}

#[derive(Default)]
struct Report {
    launch: Option<Result<Destination, LaunchError>>,
    issues: Vec<(Extension, Interrupted)>,
    stopped: bool,
}

fn run(
    queue: &[Extension],
    stop: &AtomicBool,
    current: impl Fn(Extension) -> bool,
    open: impl FnOnce() -> Result<Destination, LaunchError>,
    mut apply: impl FnMut(Extension, usize) -> Result<(), Interrupted>,
) -> Report {
    let mut launch = Some(open);
    let mut report = Report::default();
    let mut missed_row = false;
    for (index, &ext) in queue.iter().enumerate() {
        if cancelled(stop) {
            break;
        }
        if current(ext) {
            missed_row = false;
            continue;
        }
        if let Some(open) = launch.take() {
            report.launch = Some(open());
            if report.launch != Some(Ok(Destination::Application)) {
                break;
            }
        }
        if cancelled(stop) {
            break;
        }
        if let Err(issue) = apply(ext, index) {
            report.issues.push((ext, issue));
            // Missing individual rows can be skipped. If the layout itself
            // is unrecognized, don't wait through the whole list of formats.
            match issue {
                Interrupted::Unconfirmed => missed_row = false,
                Interrupted::MissingRow if !missed_row => missed_row = true,
                _ => break,
            }
        } else {
            missed_row = false;
        }
    }
    report.stopped = cancelled(stop);
    report
}

impl Report {
    fn launched(result: Result<Destination, LaunchError>) -> Self {
        Self {
            launch: Some(result),
            ..Self::default()
        }
    }

    fn finish(&self, task: &Task, assigned: &[Extension], elapsed: Duration) -> Feedback {
        let (queue, mode) = match task {
            Task::Associate(queue, mode) => (queue.as_slice(), Some(*mode)),
            _ => (&[][..], None),
        };
        let remaining: Vec<_> = queue
            .iter()
            .copied()
            .filter(|ext| !assigned.contains(ext))
            .collect();
        let count = queue.len() - remaining.len();
        let mut feedback = self.summary(&remaining, mode, count, queue.len());
        // Only structured, non-personal fields. No OS error text, paths, usernames or window titles.
        let issues = self
            .issues
            .iter()
            .map(|(ext, stage)| format!(".{ext}={stage:?}"))
            .collect::<Vec<_>>()
            .join(",");
        feedback.diagnostic = format!(
            "{}\nmode={mode:?} launch={:?} elapsed={}ms stopped={}\nverified={count}/{} remaining={} stages={issues}",
            environment_summary(),
            self.launch,
            elapsed.as_millis(),
            self.stopped,
            queue.len(),
            remaining.join(",")
        );
        feedback
    }

    fn summary(
        &self,
        remaining: &[Extension],
        mode: Option<Confirmation>,
        count: usize,
        total: usize,
    ) -> Feedback {
        let message = |text: &str, next, error| Feedback {
            message: text.into(),
            next,
            error,
            diagnostic: String::new(),
        };
        match self.launch {
            Some(Err(LaunchError::Registration)) => {
                return message(
                    "无法注册轻匣，请检查「右键菜单 → 打开方式」和当前用户权限。",
                    Next::Settings,
                    true,
                );
            }
            Some(Err(LaunchError::Settings)) => {
                return message(
                    "无法打开系统设置，请手动前往「应用 → 默认应用」。",
                    Next::Settings,
                    true,
                );
            }
            Some(Ok(Destination::General)) => {
                return message(
                    "已打开默认应用页，请查找 QingBox 并选择格式。",
                    Next::Settings,
                    false,
                );
            }
            _ if mode.is_none() => {
                return message(
                    "请在系统设置中选择格式，返回后自动刷新。",
                    Next::Settings,
                    false,
                );
            }
            _ => {}
        }
        if remaining.is_empty() {
            return message(
                &format!("已全部关联，所选 {total} 项现在都由轻匣打开。"),
                Next::Batch,
                false,
            );
        }
        let status = format!("已关联 {count}/{total}");
        if self.stopped {
            return message(
                &format!("已停止，{status}。未完成项已保留勾选。"),
                Next::Batch,
                false,
            );
        }
        if self.launch.is_none() {
            return message(
                "当前系统请使用 Windows 设置选择格式。",
                Next::Settings,
                false,
            );
        }
        let (ext, issue) = self
            .issues
            .iter()
            .rev()
            .find(|(ext, why)| remaining.contains(ext) && *why != Interrupted::Unconfirmed)
            .copied()
            .unwrap_or((remaining[0], Interrupted::Unconfirmed));
        let (reason, next) = match issue {
            Interrupted::Stopped => ("未确认，已停止", Next::Confirm),
            Interrupted::Focus => (
                "窗口已切换，已停止",
                if mode == Some(Confirmation::Batch) {
                    Next::Batch
                } else {
                    Next::Confirm
                },
            ),
            Interrupted::Automation => ("无法读取系统控件", Next::Settings),
            Interrupted::Settings => ("未识别轻匣设置页", Next::Settings),
            Interrupted::MissingRow => ("未找到格式按钮", Next::Settings),
            Interrupted::Picker => ("未识别选择框", Next::Settings),
            Interrupted::Choice => ("无法唯一选中轻匣", Next::Settings),
            Interrupted::Return => ("未返回设置页", Next::Settings),
            Interrupted::Unconfirmed if mode == Some(Confirmation::Batch) => {
                ("更改未生效", Next::Confirm)
            }
            Interrupted::Unconfirmed => ("更改未生效", Next::Settings),
        };
        let hint = match next {
            Next::Batch => "可重新尝试",
            Next::Confirm => "可逐项确认",
            Next::Settings => "请用系统设置",
        };
        message(
            &format!("{status}，.{ext} {reason}。{hint}。"),
            next,
            !matches!(issue, Interrupted::Focus | Interrupted::Stopped),
        )
    }
}

pub(super) fn environment_summary() -> String {
    let env = Environment::current();
    let value = |n: Option<u32>| n.map(|n| n.to_string()).unwrap_or_else(|| "?".into());
    format!(
        "QingBox {} Windows {}.{} UI={} packaged={} guided={}",
        env!("CARGO_PKG_VERSION"),
        value(env.build),
        value(env.revision),
        env.language,
        env.packaged,
        env.can_guide()
    )
}
