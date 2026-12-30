use super::{Desktop, Mode, Outcome, PasswordDialog, PasswordUse};
use anyhow::{Context, Result};
use qingbox::{Action, ReadOptions, needs_password, process_with};
use std::{
    collections::{HashSet, VecDeque},
    path::{Path, PathBuf},
};
use zeroize::Zeroizing;

pub(super) enum State {
    Waiting,
    Active,
    Done(PathBuf),
    Failed(String),
    Locked { retry: bool },
    Skipped,
}

pub(super) struct Item {
    pub source: PathBuf,
    pub state: State,
}

#[derive(Default)]
pub(super) struct Summary {
    pub waiting: usize,
    pub done: usize,
    pub locked: usize,
    pub failed: usize,
    pub skipped: usize,
}

#[derive(Default)]
pub(super) struct BatchPage {
    pub items: Vec<Item>,
    pub parent: Option<PathBuf>,
    pub here: bool,
    pub active: Option<usize>,
    plan: VecDeque<usize>,
    stopping: bool,
    supplied: bool,
}

impl BatchPage {
    pub fn summary(&self) -> Summary {
        let mut sums = Summary::default();
        for item in &self.items {
            match item.state {
                State::Done(_) => sums.done += 1,
                State::Failed(_) => sums.failed += 1,
                State::Locked { .. } => sums.locked += 1,
                State::Skipped => sums.skipped += 1,
                State::Waiting => sums.waiting += 1,
                State::Active => (),
            }
        }
        sums
    }

    pub fn add(&mut self, paths: Vec<PathBuf>) {
        let mut seen: HashSet<_> = self.items.iter().map(|i| i.source.clone()).collect();
        let first_parts = paths
            .iter()
            .chain(seen.iter())
            .filter(|p| p.extension().is_some_and(|e| e == "001"))
            .cloned()
            .collect::<HashSet<_>>();
        // 只有用户也选择了首卷，才把同一套字节分卷合并为一个任务。
        let continuation = |path: &Path| {
            let Some(ext) = path.extension().and_then(|v| v.to_str()) else {
                return false;
            };
            let Some(base) = path.file_stem().map(Path::new) else {
                return false;
            };
            ext.len() == 3
                && ext.bytes().all(|b| b.is_ascii_digit())
                && ext.parse::<u16>().is_ok_and(|n| n > 1)
                && base
                    .extension()
                    .is_some_and(|e| e.eq_ignore_ascii_case("zip") || e.eq_ignore_ascii_case("7z"))
                && first_parts.contains(&path.with_extension("001"))
        };
        self.items
            .retain(|item| !matches!(item.state, State::Waiting) || !continuation(&item.source));
        for source in paths {
            if !continuation(&source) && seen.insert(source.clone()) {
                self.items.push(Item {
                    source,
                    state: State::Waiting,
                });
            }
        }
    }
}

impl Desktop {
    pub(super) fn batch_start(&mut self, retry: bool) {
        if self.mode != Mode::Batch || self.running.is_some() {
            return;
        }
        self.batch.plan = self
            .batch
            .items
            .iter()
            .enumerate()
            .filter_map(|(index, item)| {
                let matches = if retry {
                    matches!(item.state, State::Failed(_) | State::Skipped)
                } else {
                    matches!(item.state, State::Waiting)
                };
                matches.then_some(index)
            })
            .collect();
        self.batch_next(None);
    }

    pub(super) fn batch_one(&mut self, index: usize, password: Option<Zeroizing<String>>) {
        if self.mode != Mode::Batch || self.running.is_some() {
            return;
        }
        let Some(item) = self.batch.items.get(index) else {
            return;
        };
        match item.state {
            State::Locked { retry } if password.is_none() => {
                self.password_dialog = Some(PasswordDialog::new(PasswordUse::Batch(index), retry));
                return;
            }
            State::Done(_) | State::Active => return,
            _ => (),
        }
        self.batch.plan = VecDeque::from([index]);
        self.batch_next(password);
    }

    fn batch_next(&mut self, password: Option<Zeroizing<String>>) {
        if self.closing || self.running.is_some() {
            return;
        }
        let Some(index) = self.batch.plan.pop_front() else {
            return;
        };
        let item = &mut self.batch.items[index];
        let input = item.source.clone();
        let target = self
            .batch
            .parent
            .clone()
            .or_else(|| input.parent().map(Path::to_owned));
        item.state = State::Active;
        self.batch.active = Some(index);
        self.batch.stopping = false;
        self.batch.supplied = password.is_some();
        let here = self.batch.here;
        let strict = self.prefs.strict;
        self.start("批量解压", move |progress| {
            let parent = target.as_deref().context("无法确定解压位置")?;
            anyhow::ensure!(!input.is_dir(), "请选择压缩包，批量解压不会扫描文件夹");
            let options = ReadOptions {
                password: password.as_ref().map(|p| p.as_str()),
                ..Default::default()
            };
            let report = process_with(
                &input,
                if here {
                    Action::Here(parent, strict)
                } else if strict {
                    Action::ExtractStrict(parent)
                } else {
                    Action::Extract(parent)
                },
                progress,
                options,
            )?;
            Ok(Outcome::Written(report.output.context("未生成解压结果")?))
        });
        if self.running.is_none() {
            // 无法启动工作线程时，保留全部未执行的任务，避免反复重试。
            self.batch.items[index].state = State::Waiting;
            self.batch.active = None;
            self.batch.plan.clear();
        }
    }

    pub(super) fn batch_finished(&mut self, result: Result<Outcome>, cancelled: bool) {
        let Some(index) = self.batch.active.take() else {
            return;
        };
        self.batch.items[index].state = match result {
            Ok(Outcome::Written(folder)) => State::Done(folder),
            Err(_) if cancelled && self.batch.stopping => State::Waiting,
            Err(_) if cancelled => State::Skipped,
            Err(e) if needs_password(&e) => State::Locked {
                retry: self.batch.supplied,
            },
            Err(e) => State::Failed(format!("{e:#}")),
            _ => State::Failed("解压任务返回异常结果".into()),
        };
        if self.batch.stopping || self.closing {
            self.batch.plan.clear();
        } else {
            self.batch_next(None);
        }
    }

    pub(super) fn batch_cancel(&mut self, stop: bool) {
        if let Some(job) = &self.running
            && self.batch.active.is_some()
        {
            self.batch.stopping |= stop;
            job.progress.cancel();
        }
    }
}
