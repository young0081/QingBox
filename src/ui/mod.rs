mod art;
mod batch;
mod batch_view;
#[cfg(windows)]
mod defaults;
mod inspect;
mod listing;
#[cfg(windows)]
mod menu;
mod modify;
pub(crate) mod quick;
mod settings;
mod theme;
mod view;
mod window;

use anyhow::{Context as _, Result};
use eframe::egui::{Context, Key, ViewportCommand};
use qingbox::{
    Action, PackFormat, Progress, ReadOptions, Report, ZipEncoding, create_with_options,
    intended_folder, needs_password, process_with,
};
use rfd::FileDialog;
use std::collections::HashSet;
use std::{
    path::{Path, PathBuf},
    sync::mpsc::{self, Receiver, TryRecvError},
    thread,
    time::Duration,
};
use zeroize::Zeroizing;

#[cfg(windows)]
pub(crate) use qingbox_shell::EXTENSIONS as ARCHIVE_EXTENSIONS;
#[cfg(not(windows))]
pub(crate) const ARCHIVE_EXTENSIONS: &[&str] = &[
    "zip", "7z", "rar", "tar", "gz", "bz2", "xz", "tgz", "tbz", "tbz2", "txz", "jar", "apk", "cbz",
    "zst", "zstd", "tzst", "001", "cab", "iso", "wim", "lzh", "lha", "deb", "rpm", "cpio",
];

#[derive(Clone, Copy, PartialEq)]
enum Mode {
    Extract,
    Batch,
    Pack,
}

#[derive(Clone, Copy)]
enum ReadTask {
    List(ZipEncoding),
    Test,
    Inspect(usize),
    #[cfg(windows)]
    Drag(usize),
    Extract,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum PasswordUse {
    Read,
    Batch(usize),
    Create,
}

struct PasswordDialog {
    purpose: PasswordUse,
    repeat: Zeroizing<String>,
    draft: Zeroizing<String>,
    retry: bool,
    focused: bool,
}

impl PasswordDialog {
    fn new(purpose: PasswordUse, retry: bool) -> Self {
        Self {
            purpose,
            draft: Zeroizing::default(),
            repeat: Zeroizing::default(),
            retry,
            focused: false,
        }
    }
}

enum Outcome {
    Listed(Report),
    Tested,
    Inspected(inspect::Inspector),
    #[cfg(windows)]
    Drag(qingbox::Stage, PathBuf),
    Scanned(qingbox::Interrupted),
    Cleaned(usize),
    Copied(PathBuf, u64),
    Written(PathBuf),
}

struct Running {
    started: std::time::Instant,
    label: &'static str,
    progress: Progress,
    receiver: Receiver<Result<Outcome>>,
    total: Option<u64>,
}

#[derive(Default)]
struct ArchivePage {
    source: Option<PathBuf>,
    parent: Option<PathBuf>,
    preview: Option<PathBuf>,
    report: Option<Report>,
    query: String,
    last_pick: Option<(usize, f64)>,
    context_at: Option<eframe::egui::Pos2>,
    folder: Option<String>,
    folders: std::collections::HashMap<usize, listing::Folder>,
    visible: Vec<usize>,
    sort: Option<listing::Sort>,
    order: Vec<usize>,
    size: Option<u64>,
    encoding: ZipEncoding,
    selected: HashSet<usize>,
    password: Zeroizing<String>,
    pending: Option<ReadTask>,
    here: bool,
}

#[derive(Default)]
struct PackPage {
    inputs: Vec<PathBuf>,
    target: Option<PathBuf>,
    format: PackFormat,
    encrypted: bool,
    split_mib: u64,
}

impl PackPage {
    fn set_format(&mut self, format: PackFormat) {
        if let Some(path) = self.target.as_mut()
            && let Some(name) = path.file_name().and_then(|n| n.to_str())
            && name.to_ascii_lowercase().ends_with(self.format.suffix())
        {
            let stem = &name[..name.len() - self.format.suffix().len()];
            path.set_file_name(format!("{stem}{}", format.suffix()));
        }
        self.format = format;
        self.encrypted &= format.supports_password();
        if !format.supports_password() {
            self.split_mib = 0;
        }
    }
}

impl ArchivePage {
    fn toggle(&mut self, index: usize, picked: bool) {
        let Some(report) = &self.report else { return };
        if let Some(group) = self.folders.get(&index) {
            for i in &group.members {
                if picked {
                    self.selected.insert(*i);
                } else {
                    self.selected.remove(i);
                }
            }
            if !picked {
                self.forget_parents(index);
            }
            return;
        }
        let entry = &report.entries[index];
        if picked {
            self.selected.insert(index);
        } else {
            self.selected.remove(&index);
        }
        if entry.directory {
            let prefix = format!("{}/", entry.name);
            for (i, child) in report.entries.iter().enumerate() {
                if child.name.starts_with(&prefix) {
                    if picked {
                        self.selected.insert(i);
                    } else {
                        self.selected.remove(&i);
                    }
                }
            }
        }
        if !picked {
            self.forget_parents(index);
        }
    }
    fn forget_parents(&mut self, index: usize) {
        let Some(report) = &self.report else { return };
        let entry = &report.entries[index];
        if entry.name.contains('/') {
            self.selected.retain(|&i| {
                let parent = &report.entries[i];
                !parent.directory
                    || !entry
                        .name
                        .strip_prefix(&parent.name)
                        .is_some_and(|s| s.starts_with('/'))
            });
        }
    }

    fn select_visible(&mut self, picked: bool) {
        for g in self.folders.values() {
            if picked {
                self.selected.extend(&g.members);
            } else {
                for i in &g.members {
                    self.selected.remove(i);
                }
            }
        }
        if picked {
            self.selected.extend(&self.visible);
        } else {
            for i in &self.visible {
                self.selected.remove(i);
            }
            if self.folder.is_some()
                && let Some(&i) = self.visible.first()
            {
                self.forget_parents(i);
            }
        }
    }
}

pub struct Desktop {
    quick_window: bool,
    art: art::Images,
    theme_file: Option<PathBuf>,
    prefs: settings::Preferences,
    settings: Option<settings::Dialog>,
    inspector: Option<inspect::Inspector>,
    cleanup: Option<qingbox::Interrupted>,
    edit: Option<modify::Edit>,
    ctx: Context,
    batch: batch::BatchPage,
    mode: Mode,
    archive: ArchivePage,
    pack: PackPage,
    running: Option<Running>,
    status: String,
    finished: Option<PathBuf>,
    help: bool,
    #[cfg(windows)]
    menu: Option<menu::Dialog>,
    password_dialog: Option<PasswordDialog>,
    error: Option<String>,
    closing: bool,
}

impl Desktop {
    pub fn new(ctx: &Context, args: impl Iterator<Item = std::ffi::OsString>) -> Result<Self> {
        Self::init(ctx, args, theme::preference_path())
    }

    #[cfg(test)]
    pub(crate) fn with_args(
        ctx: &Context,
        args: impl Iterator<Item = std::ffi::OsString>,
    ) -> Result<Self> {
        Self::init(ctx, args, None)
    }

    fn init(
        ctx: &Context,
        args: impl Iterator<Item = std::ffi::OsString>,
        theme_file: Option<PathBuf>,
    ) -> Result<Self> {
        let prefs = theme_file
            .as_ref()
            .map(|path| settings::Preferences::load(&path.with_file_name("settings.ini")))
            .unwrap_or_default();
        let mut args = args.peekable();
        let quick_window = quick::handles(args.peek());
        let mut app = Self {
            quick_window,
            art: art::init(ctx, quick_window)?,
            theme_file,
            prefs,
            settings: None,
            inspector: None,
            cleanup: None,
            edit: None,
            ctx: ctx.clone(),
            batch: batch::BatchPage::default(),
            mode: Mode::Extract,
            archive: ArchivePage::default(),
            pack: PackPage {
                format: prefs.format,
                ..Default::default()
            },
            running: None,
            status: String::new(),
            finished: None,
            help: false,
            #[cfg(windows)]
            menu: None,
            password_dialog: None,
            error: None,
            closing: false,
        };
        if let Some(path) = &app.theme_file {
            ctx.set_theme(theme::load(path));
        }
        let here = args.peek().is_some_and(|a| a == "--extract-here");
        let quick_pack = quick::pack_format(args.peek());
        if quick_pack.is_some() || args.peek().is_some_and(|a| a == "--create") {
            app.mode = Mode::Pack;
            args.next();
            if let Some(format) = quick_pack {
                app.pack.format = format;
            }
        } else if quick_window || args.peek().is_some_and(|a| a == "--open") {
            args.next();
        } else if args.peek().is_some_and(|a| a == "--batch") {
            app.mode = Mode::Batch;
            args.next();
        }
        let paths: Vec<_> = args
            .map(PathBuf::from)
            .map(|p| std::path::absolute(&p).unwrap_or(p))
            .collect();
        anyhow::ensure!(
            !quick_window || !paths.is_empty(),
            "未选择要处理的文件或文件夹。"
        );
        if quick_pack.is_some() {
            let [input] = paths.as_slice() else {
                anyhow::bail!("快捷压缩只支持单选。多选时请使用「用轻匣压缩」。");
            };
            anyhow::ensure!(input.file_name().is_some(), "无法直接压缩根目录");
        }
        app.add(paths);
        if let Some(format) = quick_pack {
            let input = app.pack.inputs[0].clone();
            let label = if format.is_seven() {
                "正在压缩为 7Z"
            } else {
                "正在压缩为 ZIP"
            };
            app.start(label, move |progress| {
                let output = if format.is_seven() {
                    qingbox::seven_item(&input, prefs.strict, progress)?
                } else {
                    qingbox::zip_folder(&input, prefs.strict, progress)?
                };
                Ok(Outcome::Written(output))
            });
        } else if quick_window && app.mode == Mode::Batch {
            app.batch.here = here;
            app.batch_start(false);
        } else if quick_window && app.error.is_none() {
            app.archive.here = here;
            app.read(ReadTask::Extract);
        }
        Ok(app)
    }

    fn switch_mode(&mut self, mode: Mode) {
        if self.mode != mode && self.running.is_none() {
            self.mode = mode;
            self.reset_result();
            if mode == Mode::Extract {
                self.preview();
            }
        }
    }

    fn reset_result(&mut self) {
        self.finished = None;
        self.status.clear();
    }

    fn ready(&self) -> bool {
        match self.mode {
            Mode::Extract => self.archive.report.is_some() && self.archive.preview.is_some(),
            Mode::Batch => {
                let s = self.batch.summary();
                s.waiting + s.failed + s.skipped + s.locked > 0
            }
            Mode::Pack => !self.pack.inputs.is_empty() && self.pack.target.is_some(),
        }
    }

    fn start(
        &mut self,
        label: &'static str,
        f: impl FnOnce(&Progress) -> Result<Outcome> + Send + 'static,
    ) {
        if self.running.is_some() {
            return;
        }
        self.reset_result();
        let progress = Progress::default();
        let worker = progress.clone();
        let repaint = self.ctx.clone();
        let (tx, receiver) = mpsc::channel();
        let result = thread::Builder::new()
            .name("archive".to_string())
            .stack_size(8 << 20)
            .spawn(move || {
                let _ = tx.send(f(&worker));
                repaint.request_repaint();
            });
        match result {
            Ok(_) => {
                self.running = Some(Running {
                    started: std::time::Instant::now(),
                    label,
                    progress,
                    receiver,
                    total: None,
                })
            }
            Err(err) => self.error = Some(format!("任务启动失败\n{err}")),
        }
    }

    fn request_close(&mut self) {
        self.closing = true;
        if self.running.is_some() {
            self.cancel_current();
        } else {
            self.ctx.send_viewport_cmd(ViewportCommand::Close);
        }
    }

    fn cancel_current(&mut self) {
        if self.mode == Mode::Batch && self.batch.active.is_some() {
            self.batch_cancel(true);
        } else if let Some(job) = &self.running {
            job.progress.cancel();
        }
    }

    fn poll(&mut self, ctx: &Context) {
        if self.running.is_none() {
            return;
        }
        // 在消费上个任务的结果前处理退出，避免同一帧又开始下一个包。
        self.closing |= ctx.input(|i| i.viewport().close_requested());
        if self.closing || (!self.help && ctx.input(|i| i.key_pressed(Key::Escape))) {
            self.cancel_current();
        }
        let Some(job) = &self.running else { return };
        let result = match job.receiver.try_recv() {
            Ok(value) => value,
            Err(TryRecvError::Empty) => {
                if self.closing {
                    ctx.send_viewport_cmd(ViewportCommand::CancelClose);
                }
                ctx.request_repaint_after(Duration::from_millis(40));
                return;
            }
            Err(TryRecvError::Disconnected) => Err(anyhow::anyhow!("工作线程意外结束")),
        };
        let cancelled = job.progress.cancelled();
        self.running = None;
        if self.batch.active.is_some() {
            self.batch_finished(result, cancelled);
            if self.closing {
                ctx.send_viewport_cmd(ViewportCommand::Close);
            }
            return;
        }
        match result {
            Ok(Outcome::Listed(report)) => {
                if let Some(ReadTask::List(encoding)) = self.archive.pending {
                    self.archive.encoding = encoding;
                }
                self.archive.query.clear();
                self.archive.selected.clear();
                self.archive.size = report.entries.iter().map(|e| e.size).sum();
                self.archive.sort = None;
                self.archive.order.clear();
                self.archive.report = Some(report);
                self.archive.browse(self.prefs.tree.then(String::new));
                self.preview();
            }
            Ok(Outcome::Scanned(plan)) => {
                if !self.closing && !cancelled {
                    self.cleanup = Some(plan);
                }
            }
            Ok(Outcome::Copied(path, n)) => {
                self.status = format!("副本已保存，共 {n} 项");
                self.finished = Some(path);
            }
            Ok(Outcome::Cleaned(n)) => self.status = format!("已清理 {n} 个中断任务"),
            Ok(Outcome::Inspected(data)) => {
                if !cancelled && !self.closing {
                    self.inspector = Some(data);
                }
            }
            #[cfg(windows)]
            Ok(Outcome::Drag(_hold, path)) => {
                if self.closing || cancelled || !ctx.input(|i| i.pointer.primary_down()) {
                    self.status = "已取消拖出，请按住鼠标直到文件准备好".into();
                } else {
                    match qingbox_shell::drag_file(&path) {
                        Ok(true) => self.status = "拖出完成".into(),
                        Ok(false) => self.status = "已取消拖出".into(),
                        Err(e) => self.error = Some(format!("拖出未完成\n{e}")),
                    }
                }
            }
            Ok(Outcome::Tested) => self.status = "完整性检查通过，所有条目均可读取".into(),
            Ok(Outcome::Written(path)) => {
                self.status = if self.mode == Mode::Pack {
                    if self.pack.split_mib == 0 {
                        self.pack.target = Some(path.clone());
                    }
                    "压缩完成"
                } else {
                    "解压完成"
                }
                .into();
                self.finished = Some(path);
            }
            Err(_) if cancelled => self.status = "任务已取消".into(),
            Err(e) if self.mode == Mode::Extract && needs_password(&e) => {
                let retry = !self.archive.password.is_empty();
                self.archive.password = Zeroizing::default();
                self.password_dialog = Some(PasswordDialog::new(PasswordUse::Read, retry));
            }
            Err(e) => {
                if self.mode == Mode::Extract {
                    self.archive.password = Zeroizing::default();
                }
                self.status = "处理失败，请检查文件或保存位置".into();
                self.error = Some(format!("{e:#}"));
            }
        }
        if self.closing {
            ctx.send_viewport_cmd(ViewportCommand::Close);
        }
    }

    fn preview(&mut self) {
        if let (Some(input), Some(parent)) = (&self.archive.source, &self.archive.parent) {
            match intended_folder(input, parent, self.prefs.strict) {
                Ok(path) => self.archive.preview = Some(path),
                Err(err) => {
                    self.archive.preview = None;
                    self.error = Some(format!("无法确定输出目录，请更改位置。\n{err:#}"));
                }
            }
        }
    }

    fn add(&mut self, paths: Vec<PathBuf>) {
        if paths.is_empty() || self.running.is_some() {
            return;
        }
        self.reset_result();
        if self.mode == Mode::Batch || (self.mode == Mode::Extract && paths.len() > 1) {
            self.mode = Mode::Batch;
            self.batch.add(paths);
            return;
        }
        if self.mode == Mode::Pack {
            let mut known: std::collections::HashSet<_> =
                self.pack.inputs.iter().cloned().collect();
            for path in paths {
                if known.insert(path.clone()) {
                    self.pack.inputs.push(path);
                }
            }
            if self.pack.target.is_none() {
                let first = &self.pack.inputs[0];
                let mut name = first.file_name().unwrap_or_default().to_owned();
                name.push(self.pack.format.suffix());
                self.pack.target = Some(first.with_file_name(name));
            }
        } else {
            if paths[0].is_dir() {
                self.error = Some("请选择压缩包。要打包文件夹，请切换到「压缩文件」。".into());
                return;
            }
            let input = paths[0].clone();
            let parent = self
                .archive
                .parent
                .take()
                .filter(|_| self.archive.source.is_none())
                .or_else(|| input.parent().map(Path::to_owned));
            self.archive = ArchivePage {
                source: Some(input),
                parent,
                ..Default::default()
            };
            // Direct extraction uses the streaming worker once, without a preview pass.
            if !self.quick_window {
                self.read(ReadTask::List(ZipEncoding::Standard));
            }
        }
    }

    fn choose(&mut self, folder: bool) {
        let dialog = FileDialog::new();
        let files = if self.mode != Mode::Pack {
            dialog
                .set_title("选择压缩包")
                .add_filter("压缩文件", ARCHIVE_EXTENSIONS)
                .add_filter("所有文件", &["*"])
                .pick_files()
        } else if folder {
            dialog.set_title("添加文件夹").pick_folders()
        } else {
            dialog.set_title("添加文件").pick_files()
        };
        if let Some(files) = files {
            self.add(files);
        }
    }

    fn change_target(&mut self) {
        let mut dialog = FileDialog::new();
        match self.mode {
            Mode::Extract => {
                if let Some(p) = &self.archive.parent {
                    dialog = dialog.set_directory(p);
                }
                if let Some(parent) = dialog
                    .set_title("选择解压位置，将自动新建文件夹")
                    .pick_folder()
                {
                    self.reset_result();
                    self.archive.parent = Some(parent);
                    self.preview();
                }
            }
            Mode::Batch => {
                if let Some(p) = &self.batch.parent {
                    dialog = dialog.set_directory(p);
                }
                if let Some(path) = dialog
                    .set_title("选择公共父目录，每个压缩包将独立新建文件夹")
                    .pick_folder()
                {
                    self.batch.parent = Some(path);
                }
            }
            Mode::Pack => {
                if let Some(p) = &self.pack.target {
                    if let Some(parent) = p.parent() {
                        dialog = dialog.set_directory(parent);
                    }
                    dialog =
                        dialog.set_file_name(p.file_name().unwrap_or_default().to_string_lossy());
                }
                let suffix = self.pack.format.suffix();
                if let Some(mut path) = dialog
                    .add_filter(self.pack.format.label(), &[&suffix[1..]])
                    .set_title("保存到新压缩包")
                    .save_file()
                {
                    if !path
                        .to_string_lossy()
                        .to_ascii_lowercase()
                        .ends_with(suffix)
                    {
                        path.as_mut_os_string().push(suffix);
                    }
                    if path.exists() {
                        self.error = Some("该文件已存在。轻匣会保留原件，请使用新名称。".into());
                        return;
                    }
                    self.reset_result();
                    self.pack.target = Some(path);
                }
            }
        }
    }

    fn read(&mut self, task: ReadTask) {
        if self.running.is_some() {
            return;
        }
        let Some(input) = self.archive.source.clone() else {
            return;
        };
        let parent = self.archive.parent.clone();
        let here = self.archive.here;
        let strict = self.prefs.strict;
        let single = match task {
            ReadTask::Inspect(i) => Some(i),
            #[cfg(windows)]
            ReadTask::Drag(i) => Some(i),
            _ => None,
        }
        .and_then(|i| self.archive.report.as_ref()?.entries.get(i))
        .map(|e| e.name.clone());
        let password = self.archive.password.clone();
        let encoding = match task {
            ReadTask::List(encoding) => encoding,
            _ => self.archive.encoding,
        };
        let selected = if let Some(name) = &single {
            Some(HashSet::from([name.clone()]))
        } else if matches!(task, ReadTask::Extract) && !self.archive.selected.is_empty() {
            let Some(report) = self.archive.report.as_ref() else {
                return;
            };
            Some(
                self.archive
                    .selected
                    .iter()
                    .map(|&i| report.entries[i].name.clone())
                    .collect::<HashSet<_>>(),
            )
        } else {
            None
        };
        let expected = if let Some(name) = &single {
            self.archive
                .report
                .as_ref()
                .and_then(|r| r.entries.iter().find(|e| &e.name == name)?.size)
        } else if selected.is_some() {
            self.archive.report.as_ref().and_then(|r| {
                self.archive
                    .selected
                    .iter()
                    .map(|&i| r.entries[i].size)
                    .sum::<Option<u64>>()
            })
        } else {
            self.archive.size
        };
        let total = match task {
            ReadTask::List(_) => None,
            _ if selected.is_some()
                && self
                    .archive
                    .report
                    .as_ref()
                    .is_some_and(|r| r.format == "ZIP") =>
            {
                expected
            }
            _ => self.archive.size,
        };
        self.archive.pending = Some(task);
        let label = match task {
            ReadTask::List(_) => "正在读取目录",
            ReadTask::Test => "正在检查整个压缩包",
            ReadTask::Inspect(_) => "正在预览",
            #[cfg(windows)]
            ReadTask::Drag(_) => "准备拖出，请按住鼠标",
            ReadTask::Extract => "正在解压",
        };
        self.start(label, move |progress| {
            let options = ReadOptions {
                password: (!password.is_empty()).then_some(password.as_str()),
                selected: selected.as_ref(),
                encoding,
            };
            let action = match task {
                ReadTask::List(_) => Action::List,
                ReadTask::Test => Action::Test,
                ReadTask::Inspect(_) => Action::Preview,
                #[cfg(windows)]
                ReadTask::Drag(_) => {
                    let name = single.context("未选中拖出文件")?;
                    anyhow::ensure!(
                        expected.is_some_and(|n| n <= 128 << 20),
                        "仅支持拖出 128 MiB 以内的单个文件，请改用解压"
                    );
                    let dir = qingbox::Stage::new(&std::env::temp_dir())?;
                    process_with(&input, Action::Here(dir.path(), true), progress, options)?;
                    let path = dir.path().join(name);
                    anyhow::ensure!(path.is_file(), "无法准备拖出文件");
                    return Ok(Outcome::Drag(dir, path));
                }
                ReadTask::Extract => {
                    let parent = parent.as_deref().context("请先选择解压位置")?;
                    if let Some(needed) = expected {
                        let available = fs4::available_space(parent)
                            .context("无法检查目标磁盘空间，请检查保存位置")?;
                        check_available(needed, available)?;
                    }
                    if here {
                        Action::Here(parent, strict)
                    } else if strict {
                        Action::ExtractStrict(parent)
                    } else {
                        Action::Extract(parent)
                    }
                }
            };
            let report = process_with(&input, action, progress, options)?;
            Ok(match task {
                ReadTask::List(_) => Outcome::Listed(report),
                ReadTask::Test => Outcome::Tested,
                ReadTask::Inspect(_) => Outcome::Inspected(inspect::Inspector::decode(
                    single.context("未选择文件")?,
                    &report.preview.context("预览为空")?,
                )?),
                #[cfg(windows)]
                ReadTask::Drag(_) => anyhow::bail!("拖出任务未开始"),
                ReadTask::Extract => Outcome::Written(report.output.context("未找到解压结果")?),
            })
        });
        if let Some(job) = &mut self.running {
            job.total = total;
        }
    }

    fn execute(&mut self, test: bool) {
        if self.running.is_some() {
            return;
        }
        match self.mode {
            Mode::Extract => self.read(if test {
                ReadTask::Test
            } else {
                ReadTask::Extract
            }),
            Mode::Batch => {
                let s = self.batch.summary();
                if s.waiting > 0 {
                    self.batch_start(false);
                } else if s.failed + s.skipped > 0 {
                    self.batch_start(true);
                } else if let Some(i) = self
                    .batch
                    .items
                    .iter()
                    .position(|item| matches!(item.state, batch::State::Locked { .. }))
                {
                    self.batch_one(i, None);
                } else if !self.batch.items.is_empty() {
                    self.batch = batch::BatchPage::default();
                }
            }
            Mode::Pack if self.pack.encrypted => {
                self.password_dialog = Some(PasswordDialog::new(PasswordUse::Create, false));
            }
            Mode::Pack => self.pack_files(None),
        }
    }

    fn pack_files(&mut self, password: Option<Zeroizing<String>>) {
        let Some(target) = self.pack.target.clone() else {
            return;
        };
        let inputs = self.pack.inputs.clone();
        let format = self.pack.format;
        let split = (self.pack.split_mib > 0).then_some(self.pack.split_mib << 20);
        self.start("正在压缩", move |p| {
            let published = create_with_options(
                &inputs,
                &target,
                format,
                p,
                password.as_ref().map(|p| p.as_str()),
                split,
            )?;
            Ok(Outcome::Written(published))
        });
    }

    fn events(&mut self, ctx: &Context) {
        #[cfg(windows)]
        if self.menu.is_some() {
            return;
        }
        if self.running.is_some()
            || self.closing
            || ctx.input(|i| i.viewport().close_requested())
            || self.help
            || eframe::egui::Popup::is_any_open(ctx)
            || self.edit.is_some()
            || self.cleanup.is_some()
            || self.inspector.is_some()
            || self.settings.is_some()
            || self.error.is_some()
            || self.password_dialog.is_some()
        {
            return;
        }
        if ctx.input(|i| i.modifiers.command && i.key_pressed(Key::Comma)) {
            self.settings = Some(crate::ui::settings::Dialog::new(self.prefs));
            return;
        }
        if ctx.input(|i| i.key_pressed(Key::F1)) {
            self.help = true;
            return;
        }
        for (key, mode) in [
            (Key::Num1, Mode::Extract),
            (Key::Num2, Mode::Batch),
            (Key::Num3, Mode::Pack),
        ] {
            if ctx.input_mut(|i| i.consume_key(eframe::egui::Modifiers::COMMAND, key)) {
                self.switch_mode(mode);
                return;
            }
        }
        if self.mode == Mode::Extract
            && self.archive.report.is_some()
            && ctx.input_mut(|i| i.consume_key(eframe::egui::Modifiers::COMMAND, Key::F))
        {
            ctx.memory_mut(|m| m.request_focus(listing::search_id()));
            return;
        }
        if ctx.input(|i| i.modifiers.command && i.key_pressed(Key::O)) {
            self.choose(false);
        } else if self.ready()
            && self.finished.is_none()
            && !ctx.wants_keyboard_input()
            && ctx.input(|i| i.key_pressed(Key::Enter))
        {
            self.execute(false);
        }
        let dropped = ctx.input(|i| {
            i.raw
                .dropped_files
                .iter()
                .filter_map(|f| f.path.clone())
                .collect()
        });
        self.add(dropped);
    }
}

fn check_available(needed: u64, available: u64) -> Result<()> {
    anyhow::ensure!(
        needed <= available,
        "目标磁盘空间不足，需要至少 {}，可用 {}。请更改解压位置或减少勾选项。",
        view::bytes(needed),
        view::bytes(available)
    );
    Ok(())
}

impl Desktop {
    fn frame(&mut self, ctx: &Context) {
        if self.quick_window {
            self.quick_frame(ctx);
            return;
        }
        // 先处理标题栏关闭，避免在消费队列完成消息后启动下一包。
        self.window_controls(ctx);
        self.poll(ctx);
        if self.closing && self.running.is_none() {
            return;
        }
        self.events(ctx);
        self.render(ctx);
        if self.running.is_some() {
            ctx.request_repaint_after(Duration::from_millis(40));
        }
    }
}

impl eframe::App for Desktop {
    fn update(&mut self, ctx: &Context, _: &mut eframe::Frame) {
        self.frame(ctx);
    }
}

#[cfg(test)]
mod tests;
