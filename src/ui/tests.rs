use super::*;
use eframe::egui::{
    DroppedFile, Event, FullOutput, Modifiers, OutputCommand, PointerButton, RawInput, Rect, pos2,
    vec2,
};
use std::{fs, time::Instant};

fn draw_frame(ctx: &Context, app: &mut Desktop, input: RawInput) -> FullOutput {
    ctx.run(input, |ctx| app.frame(ctx))
}

fn frame(
    ctx: &Context,
    app: &mut Desktop,
    events: Vec<Event>,
    drop: Option<PathBuf>,
) -> Vec<ViewportCommand> {
    let size = if app.quick_window {
        quick::SIZE.into()
    } else {
        vec2(680., 500.)
    };
    let input = RawInput {
        screen_rect: Some(Rect::from_min_size(pos2(0., 0.), size)),
        events,
        dropped_files: drop
            .into_iter()
            .map(|path| DroppedFile {
                path: Some(path),
                ..Default::default()
            })
            .collect(),
        ..Default::default()
    };
    let output = draw_frame(ctx, app, input);
    output.viewport_output[&eframe::egui::ViewportId::ROOT]
        .commands
        .clone()
}

fn click(ctx: &Context, app: &mut Desktop, x: f32, y: f32) {
    let pos = pos2(x, y);
    frame(ctx, app, vec![Event::PointerMoved(pos)], None);
    for pressed in [true, false] {
        frame(
            ctx,
            app,
            vec![Event::PointerButton {
                pos,
                button: PointerButton::Primary,
                pressed,
                modifiers: Modifiers::NONE,
            }],
            None,
        );
    }
}

fn wait(ctx: &Context, app: &mut Desktop) {
    let start = Instant::now();
    while app.running.is_some() {
        assert!(start.elapsed() < Duration::from_secs(8));
        thread::sleep(Duration::from_millis(10));
        frame(ctx, app, vec![], None);
    }
    assert!(app.error.is_none(), "{:?}", app.error);
}

#[test]
fn sponsor_opens_exact_link_once_in_wide_and_compact_sidebars() {
    for (size, pos) in [
        (vec2(900., 570.), pos2(90., 354.)),
        (vec2(680., 500.), pos2(32., 284.)),
    ] {
        let ctx = Context::default();
        let mut app = Desktop::with_args(&ctx, std::iter::empty()).unwrap();
        app.switch_mode(Mode::Pack);
        let mut links = |events| {
            let input = RawInput {
                screen_rect: Some(Rect::from_min_size(pos2(0., 0.), size)),
                events,
                ..Default::default()
            };
            draw_frame(&ctx, &mut app, input)
                .platform_output
                .commands
                .into_iter()
                .filter_map(|command| match command {
                    OutputCommand::OpenUrl(target) => Some(target.url),
                    _ => None,
                })
                .collect::<Vec<_>>()
        };
        let button = |pressed| Event::PointerButton {
            pos,
            button: PointerButton::Primary,
            pressed,
            modifiers: Modifiers::NONE,
        };
        assert!(links(vec![]).is_empty());
        assert!(links(vec![Event::PointerMoved(pos)]).is_empty());
        assert!(links(vec![button(true)]).is_empty());
        assert_eq!(
            links(vec![button(false)]),
            ["https://afdian.com/a/qnqinghe?utm_source=copylink&utm_medium=link"]
        );
        assert!(links(vec![]).is_empty());
        assert!(app.mode == Mode::Pack && app.running.is_none() && app.settings.is_none());
    }
}

#[test]
fn minimum_window_drop_create_search_test_and_extract() {
    let ctx = Context::default();
    let mut app = Desktop::with_args(&ctx, std::iter::empty()).unwrap();
    let dir = tempfile::tempdir().unwrap();
    let input = dir.path().join("样本");
    fs::create_dir(&input).unwrap();
    fs::write(input.join("甲.txt"), b"one").unwrap();
    fs::write(input.join("乙.txt"), b"two").unwrap();
    frame(&ctx, &mut app, vec![], None);
    click(&ctx, &mut app, 32., 194.);
    assert!(app.mode == Mode::Pack);
    frame(&ctx, &mut app, vec![], Some(input));
    assert!(app.ready());
    click(&ctx, &mut app, 580., 463.);
    wait(&ctx, &mut app);
    let zip = app.finished.clone().unwrap();
    assert!(zip.is_file());
    click(&ctx, &mut app, 32., 98.);
    assert!(app.mode == Mode::Extract);
    frame(&ctx, &mut app, vec![], Some(zip));
    wait(&ctx, &mut app);
    assert_eq!(app.archive.visible.len(), 3);
    click(&ctx, &mut app, 375., 71.);
    frame(&ctx, &mut app, vec![Event::Text("甲".to_owned())], None);
    assert_eq!(app.archive.visible.len(), 1);
    click(&ctx, &mut app, 535., 71.);
    wait(&ctx, &mut app);
    assert!(app.status.contains("完整性检查通过"));
    click(&ctx, &mut app, 580., 463.);
    wait(&ctx, &mut app);
    let folder = app.finished.unwrap();
    assert_eq!(fs::read(folder.join("甲.txt")).unwrap(), b"one");
    assert_eq!(fs::read(folder.join("乙.txt")).unwrap(), b"two");
}

#[test]
fn checkbox_selects_directory_then_excludes_one_child() {
    let ctx = Context::default();
    let mut app = Desktop::with_args(&ctx, std::iter::empty()).unwrap();
    let d = tempfile::tempdir().unwrap();
    let folder = d.path().join("生产资料");
    fs::create_dir(&folder).unwrap();
    fs::write(folder.join("abc.txt"), b"1").unwrap();
    fs::write(folder.join("abc2.txt"), b"2").unwrap();
    let archive = d.path().join("chosen.zip");
    qingbox::create_zip(&[folder], &archive, &Progress::default()).unwrap();
    frame(&ctx, &mut app, vec![], Some(archive));
    wait(&ctx, &mut app);
    click(&ctx, &mut app, 91., 154.);
    assert_eq!(app.archive.selected.len(), 3);
    click(&ctx, &mut app, 91., 190.);
    assert_eq!(app.archive.selected.len(), 1);
    let name = app.archive.report.as_ref().unwrap().entries[2].name.clone();
    click(&ctx, &mut app, 580., 463.);
    wait(&ctx, &mut app);
    let out = app.finished.unwrap();
    assert!(out.join(name).is_file());
    assert_eq!(fs::read_dir(out.join("生产资料")).unwrap().count(), 1);
}

#[test]
fn pack_formats_preserve_source_extension_and_target_directory() {
    let mut pack = PackPage {
        target: Some(PathBuf::from("D:/projects/my.v2.zip")),
        ..Default::default()
    };
    for fmt in PackFormat::ALL {
        pack.set_format(fmt);
        assert_eq!(
            pack.target.as_ref().unwrap(),
            &PathBuf::from(format!("D:/projects/my.v2{}", fmt.suffix()))
        );
    }
    pack.set_format(PackFormat::Zip);
    assert_eq!(pack.target.unwrap(), PathBuf::from("D:/projects/my.v2.zip"));
}

fn type_and_submit(ctx: &Context, app: &mut Desktop, text: &str) {
    frame(ctx, app, vec![], None);
    frame(ctx, app, vec![Event::Text(text.to_owned())], None);
    let enter = |pressed| Event::Key {
        key: Key::Enter,
        physical_key: None,
        pressed,
        repeat: false,
        modifiers: Modifiers::NONE,
    };
    frame(ctx, app, vec![enter(true)], None);
    frame(ctx, app, vec![enter(false)], None);
    wait(ctx, app);
}

#[test]
fn encrypted_zip_prompts_retries_and_clears_on_next() {
    use std::io::Write;
    let ctx = Context::default();
    let mut app = Desktop::with_args(&ctx, std::iter::empty()).unwrap();
    let d = tempfile::tempdir().unwrap();
    let archive = d.path().join("encrypted.zip");
    let mut zip = zip::ZipWriter::new(fs::File::create(&archive).unwrap());
    zip.start_file(
        "内容.txt",
        zip::write::SimpleFileOptions::default()
            .with_aes_encryption(zip::AesMode::Aes256, "test-password"),
    )
    .unwrap();
    zip.write_all(b"payload").unwrap();
    zip.finish().unwrap();
    frame(&ctx, &mut app, vec![], Some(archive));
    wait(&ctx, &mut app);
    click(&ctx, &mut app, 580., 463.);
    wait(&ctx, &mut app);
    assert!(app.password_dialog.is_some());
    type_and_submit(&ctx, &mut app, "incorrect");
    assert!(
        app.password_dialog
            .as_ref()
            .is_some_and(|d| d.retry && d.draft.is_empty())
    );
    assert_eq!(fs::read_dir(d.path()).unwrap().count(), 1);
    type_and_submit(&ctx, &mut app, "test-password");
    assert!(app.password_dialog.is_none());
    assert_eq!(
        fs::read(app.finished.as_ref().unwrap().join("内容.txt")).unwrap(),
        b"payload"
    );
    click(&ctx, &mut app, 457., 463.);
    assert!(app.archive.password.is_empty());
    assert!(app.archive.source.is_none());
}

#[test]
fn space_check_allows_exact_fit_and_rejects_shortfall() {
    check_available(100, 100).unwrap();
    assert!(check_available(101, 100).is_err());
}

fn make_package(
    root: &std::path::Path,
    name: &str,
    format: PackFormat,
    password: Option<&str>,
) -> PathBuf {
    let source = root.join("payload.txt");
    fs::write(&source, name).unwrap();
    let path = root.join(name);
    qingbox::create_archive_with_password(&[source], &path, format, &Progress::default(), password)
        .unwrap();
    path
}

#[test]
fn batch_mixed_formats_retry_failures_without_repeating_success() {
    use batch::State;
    let ctx = Context::default();
    let d = tempfile::tempdir().unwrap();
    let root = d.path();
    let output = root.join("out");
    fs::create_dir_all(output.join("同名")).unwrap();
    fs::write(output.join("同名/keep"), b"original").unwrap();
    let first = make_package(root, "同名.zip", PackFormat::Zip, None);
    let damaged = root.join("bad.zip");
    fs::write(&damaged, b"invalid").unwrap();
    let second = make_package(root, "同名.7z", PackFormat::Seven, None);
    let third = make_package(root, "third.tar.zst", PackFormat::TarZst, None);
    let fourth = root.join("patch.cab");
    let mut builder = cab::CabinetBuilder::new();
    builder
        .add_folder(cab::CompressionType::MsZip)
        .add_file("payload.txt");
    let mut writer = builder.build(fs::File::create(&fourth).unwrap()).unwrap();
    std::io::Write::write_all(&mut writer.next_file().unwrap().unwrap(), b"patch.cab").unwrap();
    writer.finish().unwrap();
    let args = [
        first.clone(),
        damaged.clone(),
        second,
        third,
        fourth,
        first.clone(),
    ]
    .into_iter()
    .map(PathBuf::into_os_string);
    let mut app = Desktop::with_args(&ctx, args).unwrap();
    assert!(app.mode == Mode::Batch);
    assert_eq!(app.batch.summary().waiting, 5);
    assert!(app.running.is_none());
    app.batch.parent = Some(output.clone());
    frame(&ctx, &mut app, vec![], None);
    click(&ctx, &mut app, 580., 463.);
    wait(&ctx, &mut app);
    assert_eq!(app.batch.summary().done, 4);
    assert_eq!(app.batch.summary().failed, 1);
    assert!(matches!(&app.batch.items[1].state,State::Failed(e) if e.contains("无法识别")));
    assert_eq!(fs::read(output.join("同名/keep")).unwrap(), b"original");
    for (folder, expected) in [
        ("同名 (2)", "同名.zip"),
        ("同名 (3)", "同名.7z"),
        ("third", "third.tar.zst"),
        ("patch", "patch.cab"),
    ] {
        assert_eq!(
            fs::read_to_string(output.join(folder).join("payload.txt")).unwrap(),
            expected
        );
    }
    fs::copy(&first, &damaged).unwrap();
    click(&ctx, &mut app, 580., 463.);
    wait(&ctx, &mut app);
    assert_eq!(app.batch.summary().done, 5);
    assert_eq!(fs::read_dir(&output).unwrap().count(), 6);
    assert!(output.join("bad/payload.txt").is_file());
    click(&ctx, &mut app, 580., 463.);
    assert!(app.batch.items.is_empty());
    assert!(output.join("bad/payload.txt").is_file());
}

#[test]
fn password_in_batch_is_per_archive_and_does_not_block_others() {
    let ctx = Context::default();
    let d = tempfile::tempdir().unwrap();
    let root = d.path();
    let a = make_package(root, "secret.zip", PackFormat::Zip, Some("one"));
    let b = make_package(root, "public.tar.gz", PackFormat::TarGz, None);
    let c = make_package(root, "other.zip", PackFormat::Zip, Some("two"));
    let mut app = Desktop::with_args(&ctx, std::iter::empty()).unwrap();
    app.add(vec![a, b, c]);
    app.execute(false);
    wait(&ctx, &mut app);
    assert_eq!(app.batch.summary().locked, 2);
    assert!(app.password_dialog.is_none());
    assert!(root.join("public/payload.txt").is_file());
    click(&ctx, &mut app, 580., 463.);
    type_and_submit(&ctx, &mut app, "wrong");
    assert!(matches!(
        app.batch.items[0].state,
        batch::State::Locked { retry: true }
    ));
    assert!(!root.join("secret").exists());
    click(&ctx, &mut app, 580., 463.);
    type_and_submit(&ctx, &mut app, "one");
    assert_eq!(app.batch.summary().done, 2);
    assert!(app.archive.password.is_empty());
    assert!(app.password_dialog.is_none());
    assert!(!root.join("other").exists());
    click(&ctx, &mut app, 580., 463.);
    type_and_submit(&ctx, &mut app, "two");
    assert_eq!(app.batch.summary().done, 3);
}

#[test]
fn batch_skip_continues_but_stop_preserves_remaining_tasks() {
    for stop in [true, false] {
        let ctx = Context::default();
        let d = tempfile::tempdir().unwrap();
        let root = d.path();
        let path = root.join("big.bin");
        fs::write(&path, vec![5; 8 * 1024 * 1024]).unwrap();
        let large = root.join("large.zip");
        qingbox::create_archive(&[path], &large, PackFormat::ZipStore, &Progress::default())
            .unwrap();
        let next = make_package(root, "next.tar", PackFormat::Tar, None);
        let mut app = Desktop::with_args(&ctx, std::iter::empty()).unwrap();
        app.add(vec![large, next]);
        app.execute(false);
        app.batch_cancel(stop);
        wait(&ctx, &mut app);
        assert!(!root.join("large").exists());
        assert!(
            !fs::read_dir(root)
                .unwrap()
                .flatten()
                .any(|e| e.file_name().to_string_lossy().starts_with(".qingbox-"))
        );
        if stop {
            assert_eq!(app.batch.summary().waiting, 2);
            assert!(!root.join("next").exists());
        } else {
            assert_eq!(app.batch.summary().skipped, 1);
            assert!(root.join("next/payload.txt").is_file());
        }
        app.execute(false);
        wait(&ctx, &mut app);
        assert_eq!(app.batch.summary().done, 2);
        assert_eq!(
            fs::metadata(root.join("large/big.bin")).unwrap().len(),
            8 * 1024 * 1024
        );
        assert!(!root.join("next (2)").exists());
    }
}

#[test]
fn batch_tab_multi_drop_and_byte_parts() {
    let ctx = Context::default();
    let mut app = Desktop::with_args(&ctx, std::iter::empty()).unwrap();
    frame(&ctx, &mut app, vec![], None);
    click(&ctx, &mut app, 32., 146.);
    assert!(app.mode == Mode::Batch);
    frame(&ctx, &mut app, vec![], Some("z.7z.003".into()));
    app.add(vec!["z.7z.002".into(), "z.7z.001".into(), "x.zip".into()]);
    assert_eq!(app.batch.items.len(), 2);
    assert_eq!(app.batch.items[0].source, PathBuf::from("z.7z.001"));
    frame(&ctx, &mut app, vec![], None);
    click(&ctx, &mut app, 623., 163.);
    assert_eq!(app.batch.items.len(), 1);
    assert_eq!(app.batch.items[0].source, PathBuf::from("x.zip"));
    assert!(app.running.is_none());
}

#[test]
fn protect_zip_requires_matching_confirmation_and_never_reuses_draft() {
    let ctx = Context::default();
    let d = tempfile::tempdir().unwrap();
    let input = d.path().join("text.txt");
    fs::write(&input, b"data").unwrap();
    let mut app = Desktop::with_args(
        &ctx,
        ["--create".into(), input.into_os_string()].into_iter(),
    )
    .unwrap();
    frame(&ctx, &mut app, vec![], None);
    click(&ctx, &mut app, 280., 118.);
    assert!(app.pack.encrypted);
    click(&ctx, &mut app, 580., 463.);
    assert!(
        app.password_dialog
            .as_ref()
            .is_some_and(|p| p.purpose == PasswordUse::Create)
    );
    app.password_dialog
        .as_mut()
        .unwrap()
        .repeat
        .push_str("different");
    type_and_submit(&ctx, &mut app, "sample");
    assert!(app.password_dialog.is_some());
    assert!(app.finished.is_none());
    let dialog = app.password_dialog.as_mut().unwrap();
    dialog.repeat = dialog.draft.clone();
    type_and_submit(&ctx, &mut app, "");
    let result = app.finished.as_ref().unwrap();
    assert!(needs_password(
        &qingbox::process(result, Action::Test, &Progress::default()).unwrap_err()
    ));
    process_with(
        result,
        Action::Test,
        &Progress::default(),
        ReadOptions {
            password: Some("sample"),
            ..Default::default()
        },
    )
    .unwrap();
    assert!(app.password_dialog.is_none());
    assert!(app.archive.password.is_empty());
    click(&ctx, &mut app, 457., 463.);
    assert!(!app.pack.encrypted);
}

#[test]
fn close_requested_before_poll_keeps_finished_output_but_never_starts_next_item() {
    use eframe::egui::{ViewportEvent, ViewportId};
    let ctx = Context::default();
    let d = tempfile::tempdir().unwrap();
    let root = d.path();
    let a = make_package(root, "complete.zip", PackFormat::Zip, None);
    let b = make_package(root, "not-started.zip", PackFormat::Zip, None);
    let mut app = Desktop::with_args(&ctx, std::iter::empty()).unwrap();
    app.add(vec![a, b]);
    app.execute(false);
    let deadline = Instant::now() + Duration::from_secs(5);
    while !root.join("complete/payload.txt").exists() {
        assert!(Instant::now() < deadline);
        thread::sleep(Duration::from_millis(5));
    }
    let mut input = RawInput::default();
    input
        .viewports
        .entry(ViewportId::ROOT)
        .or_default()
        .events
        .push(ViewportEvent::Close);
    let _ = ctx.run(input, |ctx| app.poll(ctx));
    assert!(app.closing);
    assert!(!matches!(app.batch.active, Some(1)));
    wait(&ctx, &mut app);
    assert_eq!(app.batch.summary().done, 1);
    assert_eq!(app.batch.summary().waiting, 1);
    assert!(!root.join("not-started").exists());
}

#[test]
fn multi_file_drop_queues_without_starting_and_skips_directories() {
    let ctx = Context::default();
    let d = tempfile::tempdir().unwrap();
    let root = d.path();
    let src = make_package(root, "payload.zip", PackFormat::Zip, None);
    let mut app = Desktop::with_args(&ctx, std::iter::empty()).unwrap();
    let raw = RawInput {
        dropped_files: [root.to_owned(), src]
            .into_iter()
            .map(|path| DroppedFile {
                path: Some(path),
                ..Default::default()
            })
            .collect(),
        ..Default::default()
    };
    let _ = ctx.run(raw, |ctx| app.events(ctx));
    assert!(app.mode == Mode::Batch);
    assert!(app.running.is_none());
    assert_eq!(app.batch.summary().waiting, 2);
    assert!(!root.join("payload").exists());
    app.execute(false);
    wait(&ctx, &mut app);
    assert_eq!(app.batch.summary().failed, 1);
    assert_eq!(app.batch.summary().done, 1);
    assert_eq!(
        fs::read_to_string(root.join("payload/payload.txt")).unwrap(),
        "payload.zip"
    );
}
fn command(key: Key) -> Event {
    Event::Key {
        key,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: Modifiers::COMMAND,
    }
}

#[test]
fn quick_seven_uses_standard_for_a_folder_or_file_without_changing_preferences() {
    let ctx = Context::default();
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let folder = root.join("项目 & 源码.v2");
    fs::create_dir(&folder).unwrap();
    let file = folder.join("main.rs");
    fs::write(&file, b"fn main() {}").unwrap();
    let theme = root.join("theme.txt");
    let settings = root.join("settings.ini");
    settings::Preferences {
        format: PackFormat::ZipStore,
        ..Default::default()
    }
    .save(&settings)
    .unwrap();
    let start = |path: &Path| {
        let args = ["--7z-here".into(), path.as_os_str().to_owned()];
        let mut app = Desktop::init(&ctx, args.into_iter(), Some(theme.clone())).unwrap();
        assert!(app.quick_window && app.pack.format == PackFormat::Seven);
        assert_eq!(app.running.as_ref().unwrap().label, "正在压缩为 7Z");
        wait(&ctx, &mut app);
        assert!(app.closing);
        app.finished.unwrap()
    };
    let archive = root.join("项目 & 源码.v2.7z");
    assert_eq!(start(&folder), archive);
    assert_eq!(start(&folder), root.join("项目 & 源码.v2 (2).7z"));
    let out = qingbox::process(&archive, Action::Extract(root), &Progress::default())
        .unwrap()
        .output
        .unwrap();
    assert_eq!(fs::read(out.join("main.rs")).unwrap(), b"fn main() {}");
    let single = start(&file);
    assert_eq!(single, folder.join("main.rs.7z"));
    let entries = qingbox::process(&single, Action::Test, &Progress::default())
        .unwrap()
        .entries;
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0].name, "main.rs");
    assert_eq!(
        settings::Preferences::load(&settings).format,
        PackFormat::ZipStore
    );
    assert!(Desktop::with_args(&ctx, ["--7z-here".into()].into_iter()).is_err());
    let multi = [
        "--7z-here".into(),
        folder.into_os_string(),
        file.into_os_string(),
    ];
    assert!(Desktop::with_args(&ctx, multi.into_iter()).is_err());
}

#[test]
fn quick_folder_zip_and_extract_run_once_without_a_second_click() {
    let ctx = Context::default();
    let d = tempfile::tempdir().unwrap();
    let dir = d.path().join("图集 & 备份.v2");
    fs::create_dir(&dir).unwrap();
    fs::write(dir.join("内容.txt"), "样本").unwrap();
    let theme = d.path().join("theme.txt");
    settings::Preferences {
        format: PackFormat::Seven,
        ..Default::default()
    }
    .save(&theme.with_file_name("settings.ini"))
    .unwrap();
    let args = || ["--zip-folder".into(), dir.clone().into_os_string()].into_iter();
    let mut app = Desktop::init(&ctx, args(), Some(theme.clone())).unwrap();
    wait(&ctx, &mut app);
    assert!(app.quick_window && app.closing);
    let archive = d.path().join("图集 & 备份.v2.zip");
    assert_eq!(app.finished.as_ref(), Some(&archive));
    assert_eq!(app.pack.format, PackFormat::Zip);
    let mut numbered = Desktop::init(&ctx, args(), Some(theme.clone())).unwrap();
    wait(&ctx, &mut numbered);
    assert_eq!(
        numbered.finished,
        Some(d.path().join("图集 & 备份.v2 (2).zip"))
    );
    let mut unpack = Desktop::with_args(
        &ctx,
        ["--extract-folder".into(), archive.into_os_string()].into_iter(),
    )
    .unwrap();
    wait(&ctx, &mut unpack);
    assert!(unpack.quick_window && unpack.closing && unpack.archive.report.is_none());
    let output = d.path().join("图集 & 备份.v2 (2)");
    assert_eq!(unpack.finished, Some(output.clone()));
    assert_eq!(fs::read_to_string(output.join("内容.txt")).unwrap(), "样本");
    let mut normal = Desktop::with_args(
        &ctx,
        ["--create".into(), dir.clone().into_os_string()].into_iter(),
    )
    .unwrap();
    frame(&ctx, &mut normal, vec![], None);
    assert!(
        !normal.quick_window
            && !normal.closing
            && normal.running.is_none()
            && normal.finished.is_none()
    );
    assert!(!d.path().join("图集 & 备份.v2 (3).zip").exists());
    assert!(Desktop::with_args(&ctx, ["--zip-folder".into()].into_iter()).is_err());
    assert!(
        Desktop::with_args(
            &ctx,
            [
                "--zip-folder".into(),
                dir.clone().into_os_string(),
                dir.into_os_string()
            ]
            .into_iter()
        )
        .is_err()
    );
}

#[cfg(windows)]
#[test]
fn default_formats_fit_small_window_and_return_to_unsaved_settings() {
    let ctx = Context::default();
    let mut app = Desktop::with_args(&ctx, std::iter::empty()).unwrap();
    let settle = |app: &mut Desktop| {
        for _ in 0..4 {
            frame(&ctx, app, vec![], None);
        }
    };
    settle(&mut app);
    click(&ctx, &mut app, 32., 328.);
    settle(&mut app);
    click(&ctx, &mut app, 550., 130.);
    click(&ctx, &mut app, 524., 315.);
    settle(&mut app);
    let bounds = ctx
        .memory(|m| m.area_rect(eframe::egui::Id::new("default-apps")))
        .unwrap();
    assert!(bounds.top() >= window::CAPTION && bounds.bottom() <= 500.);
    assert!(bounds.left() >= 0. && bounds.right() <= 680.);
    click(&ctx, &mut app, 430., 438.);
    settle(&mut app);
    assert!(app.settings.is_some() && !app.prefs.tree);
    click(&ctx, &mut app, 575., 440.);
    assert!(app.settings.is_none() && app.prefs.tree);
}

#[test]
fn settings_fit_small_window_and_only_save_on_apply() {
    let ctx = Context::default();
    let mut app = Desktop::with_args(&ctx, std::iter::empty()).unwrap();
    for save in [false, true] {
        frame(&ctx, &mut app, vec![], None);
        click(&ctx, &mut app, 32., 328.);
        for _ in 0..3 {
            frame(&ctx, &mut app, vec![], None);
        }
        let rect = ctx
            .memory(|m| m.area_rect(eframe::egui::Id::new("settings")))
            .unwrap();
        assert!(
            rect.top() >= window::CAPTION
                && rect.bottom() <= 500.
                && rect.left() >= 0.
                && rect.right() <= 680.,
            "{rect:?}"
        );
        click(&ctx, &mut app, 550., 130.);
        click(&ctx, &mut app, 550., 188.);
        click(&ctx, &mut app, if save { 575. } else { 468. }, 440.);
        assert!(app.settings.is_none());
        assert_eq!(app.prefs.tree, save);
        assert_eq!(app.prefs.strict, save);
    }
}

#[test]
fn explicit_quick_actions_extract_once_and_multi_select_uses_one_queue() {
    let d = tempfile::tempdir().unwrap();
    let a = make_package(d.path(), "one.zip", PackFormat::Zip, None);
    let b = make_package(d.path(), "two.zip", PackFormat::Zip, None);
    let ctx = Context::default();
    let mut app = Desktop::with_args(
        &ctx,
        ["--extract-here".into(), a.clone().into_os_string()].into_iter(),
    )
    .unwrap();
    wait(&ctx, &mut app);
    assert_eq!(app.finished.as_deref(), Some(d.path()));
    assert!(app.quick_window && app.closing);
    assert!(d.path().join("payload (2).txt").exists());
    assert!(!d.path().join("payload (3).txt").exists());
    let mut batch = Desktop::with_args(
        &ctx,
        [
            "--extract-folder".into(),
            a.into_os_string(),
            b.into_os_string(),
        ]
        .into_iter(),
    )
    .unwrap();
    wait(&ctx, &mut batch);
    assert_eq!(batch.batch.summary().done, 2);
    assert!(batch.quick_window && batch.closing);
    assert!(d.path().join("one/payload.txt").exists());
    assert!(d.path().join("two/payload.txt").exists());
}

#[test]
fn click_sort_search_and_extract_preserve_the_selected_entry() {
    use std::io::Write;
    let ctx = Context::default();
    let mut app = Desktop::with_args(&ctx, std::iter::empty()).unwrap();
    let d = tempfile::tempdir().unwrap();
    let archive = d.path().join("sort.zip");
    let mut zip = zip::ZipWriter::new(fs::File::create(&archive).unwrap());
    let options = zip::write::SimpleFileOptions::default();
    zip.add_directory("folder/", options).unwrap();
    for (name, data) in [("z.txt", "12"), ("folder/b.txt", "1234567"), ("a.txt", "1")] {
        zip.start_file(name, options).unwrap();
        zip.write_all(data.as_bytes()).unwrap();
    }
    zip.finish().unwrap();
    frame(&ctx, &mut app, vec![], Some(archive));
    wait(&ctx, &mut app);
    click(&ctx, &mut app, 635., 118.);
    assert_eq!(app.archive.visible, [2, 1, 3, 0]);
    click(&ctx, &mut app, 221., 154.);
    assert_eq!(app.archive.selected, HashSet::from([2]));
    click(&ctx, &mut app, 635., 118.);
    assert_eq!(app.archive.visible, [3, 1, 2, 0]);
    click(&ctx, &mut app, 635., 118.);
    assert_eq!(app.archive.visible, [0, 1, 2, 3]);
    click(&ctx, &mut app, 155., 118.);
    assert_eq!(app.archive.visible, [3, 0, 2, 1]);
    frame(&ctx, &mut app, vec![command(Key::F)], None);
    frame(&ctx, &mut app, vec![Event::Text("Z.".into())], None);
    assert_eq!(app.archive.visible, [1]);
    assert_eq!(app.archive.selected, HashSet::from([2]));
    click(&ctx, &mut app, 460., 71.);
    assert!(app.archive.query.is_empty());
    assert_eq!(app.archive.visible, [3, 0, 2, 1]);
    click(&ctx, &mut app, 580., 463.);
    wait(&ctx, &mut app);
    let out = app.finished.unwrap();
    assert_eq!(
        fs::read_to_string(out.join("folder/b.txt")).unwrap(),
        "1234567"
    );
    assert_eq!(fs::read_dir(out).unwrap().count(), 1);
}

#[test]
fn appearance_and_mode_shortcuts_keep_existing_inputs() {
    use eframe::egui::Theme;
    let ctx = Context::default();
    let mut app = Desktop::with_args(&ctx, std::iter::empty()).unwrap();
    let d = tempfile::tempdir().unwrap();
    let path = d.path().join("preferences/theme.txt");
    app.theme_file = Some(path.clone());
    assert_eq!(theme::load(&path), Theme::Dark);
    frame(&ctx, &mut app, vec![command(Key::Num3)], None);
    assert!(app.mode == Mode::Pack);
    app.add(vec![d.path().join("私密路径.txt")]);
    click(&ctx, &mut app, 32., 460.);
    assert_eq!(theme::load(&path), Theme::Light);
    assert_eq!(fs::read(&path).unwrap(), b"light\n");
    assert!(!ctx.style().visuals.dark_mode);
    frame(&ctx, &mut app, vec![command(Key::Num2)], None);
    assert!(app.mode == Mode::Batch);
    frame(&ctx, &mut app, vec![command(Key::Num1)], None);
    assert!(app.mode == Mode::Extract);
    click(&ctx, &mut app, 32., 460.);
    assert_eq!(fs::read(&path).unwrap(), b"dark\n");
    assert!(ctx.style().visuals.dark_mode);
    assert_eq!(app.pack.inputs, [d.path().join("私密路径.txt")]);
    fs::write(&path, b"unrecognized").unwrap();
    assert_eq!(theme::load(&path), Theme::Dark);
}

fn pointer(x: f32, y: f32, pressed: bool) -> Event {
    Event::PointerButton {
        pos: pos2(x, y),
        button: PointerButton::Primary,
        pressed,
        modifiers: Modifiers::NONE,
    }
}

#[cfg(windows)]
#[test]
fn compact_explorer_dialog_blocks_mode_switch_and_drops() {
    let ctx = Context::default();
    let mut app = Desktop::with_args(&ctx, std::iter::empty()).unwrap();
    frame(&ctx, &mut app, vec![], None);
    click(&ctx, &mut app, 32., 372.);
    assert!(app.menu.is_some());
    frame(
        &ctx,
        &mut app,
        vec![command(Key::Num3)],
        Some("ignore.zip".into()),
    );
    assert!(app.mode == Mode::Extract);
    assert!(app.archive.source.is_none());
    assert!(app.running.is_none());
    let start = Instant::now();
    while app.menu.is_some() {
        assert!(start.elapsed() < Duration::from_secs(5));
        thread::sleep(Duration::from_millis(10));
        frame(
            &ctx,
            &mut app,
            vec![Event::Key {
                key: Key::Escape,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: Modifiers::NONE,
            }],
            None,
        );
    }
    assert!(app.error.is_none());
}

#[test]
fn shell_arguments_preview_without_writing_or_splitting_paths() {
    let dir = tempfile::tempdir().unwrap();
    let input = make_package(dir.path(), "测试 & 100% 资料.zip", PackFormat::Zip, None);
    let ctx = Context::default();
    let mut app = Desktop::with_args(&ctx, [input.clone().into_os_string()].into_iter()).unwrap();
    wait(&ctx, &mut app);
    assert!(app.mode == Mode::Extract && app.ready());
    assert_eq!(app.archive.source.as_ref(), Some(&input));
    assert!(!app.archive.preview.unwrap().exists());
    let folder = dir.path().join("目录 & 100% 资料");
    fs::create_dir(&folder).unwrap();
    for path in [input, folder] {
        let app = Desktop::with_args(
            &ctx,
            ["--create".into(), path.clone().into_os_string()].into_iter(),
        )
        .unwrap();
        assert!(app.mode == Mode::Pack && app.ready() && app.running.is_none());
        assert_eq!(app.pack.inputs, [path]);
        assert!(!app.pack.target.unwrap().exists());
    }
}

#[test]
fn native_caption_drag_and_all_resize_directions() {
    use eframe::egui::viewport::ResizeDirection::*;
    let ctx = Context::default();
    let mut app = Desktop::with_args(&ctx, std::iter::empty()).unwrap();
    frame(&ctx, &mut app, vec![], None);
    for (x, y, expected) in [
        (1., 1., NorthWest),
        (340., 1., North),
        (679., 1., NorthEast),
        (679., 250., East),
        (679., 499., SouthEast),
        (340., 499., South),
        (1., 499., SouthWest),
        (1., 250., West),
    ] {
        frame(&ctx, &mut app, vec![Event::PointerMoved(pos2(x, y))], None);
        let commands = frame(&ctx, &mut app, vec![pointer(x, y, true)], None);
        assert!(
            commands.contains(&ViewportCommand::BeginResize(expected)),
            "{commands:?}"
        );
        assert!(!commands.contains(&ViewportCommand::StartDrag));
        frame(&ctx, &mut app, vec![pointer(x, y, false)], None);
    }
    frame(
        &ctx,
        &mut app,
        vec![Event::PointerMoved(pos2(310., 20.))],
        None,
    );
    frame(&ctx, &mut app, vec![pointer(310., 20., true)], None);
    let commands = frame(
        &ctx,
        &mut app,
        vec![Event::PointerMoved(pos2(350., 24.))],
        None,
    );
    assert!(
        commands.contains(&ViewportCommand::StartDrag),
        "{commands:?}"
    );
}

#[test]
fn caption_close_defers_quit_until_batch_worker_stops() {
    let ctx = Context::default();
    let mut app = Desktop::with_args(&ctx, std::iter::empty()).unwrap();
    app.add(vec!["active.zip".into(), "next.zip".into()]);
    let (tx, receiver) = mpsc::channel();
    let progress = Progress::default();
    app.running = Some(Running {
        started: std::time::Instant::now(),
        label: "批量解压",
        progress: progress.clone(),
        receiver,
        total: None,
    });
    app.batch.active = Some(0);
    app.batch.items[0].state = batch::State::Active;
    frame(&ctx, &mut app, vec![], None);
    frame(
        &ctx,
        &mut app,
        vec![Event::PointerMoved(pos2(657., 20.))],
        None,
    );
    frame(&ctx, &mut app, vec![pointer(657., 20., true)], None);
    let commands = frame(&ctx, &mut app, vec![pointer(657., 20., false)], None);
    assert!(app.closing && progress.cancelled());
    assert!(!commands.contains(&ViewportCommand::Close));
    tx.send(Err(anyhow::anyhow!("已取消"))).unwrap();
    let commands = frame(&ctx, &mut app, vec![], None);
    assert!(commands.contains(&ViewportCommand::Close));
    assert_eq!(app.batch.summary().waiting, 2);
    assert!(app.running.is_none());
}
#[test]
fn caption_controls_support_display_scaling_and_maximized_edges() {
    use eframe::egui::{Theme, ViewportId};
    for (width, height, dpi, theme) in [
        (680., 500., 1., Theme::Dark),
        (799., 525., 1.25, Theme::Light),
        (800., 560., 1.5, Theme::Dark),
        (900., 570., 1.75, Theme::Light),
    ] {
        let ctx = Context::default();
        let mut app = Desktop::with_args(&ctx, std::iter::empty()).unwrap();
        ctx.set_theme(theme);
        let mut step = |events: Vec<Event>, maximized: bool| {
            let mut input = RawInput {
                screen_rect: Some(Rect::from_min_size(pos2(0., 0.), vec2(width, height))),
                events,
                ..Default::default()
            };
            let viewport = input.viewports.entry(ViewportId::ROOT).or_default();
            viewport.native_pixels_per_point = Some(dpi);
            viewport.maximized = Some(maximized);
            let out = ctx.run(input, |ctx| {
                app.window_controls(ctx);
                app.render(ctx);
            });
            assert_eq!(ctx.pixels_per_point(), dpi);
            out.viewport_output[&ViewportId::ROOT].commands.clone()
        };
        step(vec![], false);
        for (x, y, maximized, expected) in [
            (width - 115., 20., false, ViewportCommand::Minimized(true)),
            (width - 69., 20., false, ViewportCommand::Maximized(true)),
            (width - 69., 20., true, ViewportCommand::Maximized(false)),
            (width - 1., 1., true, ViewportCommand::Close),
        ] {
            step(vec![Event::PointerMoved(pos2(x, y))], maximized);
            let down = step(vec![pointer(x, y, true)], maximized);
            assert!(
                !down
                    .iter()
                    .any(|c| matches!(c, ViewportCommand::BeginResize(_)))
            );
            let up = step(vec![pointer(x, y, false)], maximized);
            assert!(up.contains(&expected), "{dpi} {up:?}");
        }
    }
}

#[test]
fn implicit_directories_are_navigable_and_preview_never_extracts() {
    use std::io::Write;
    let ctx = Context::default();
    let dir = tempfile::tempdir().unwrap();
    let archive = dir.path().join("implicit.zip");
    let mut writer = zip::ZipWriter::new(fs::File::create(&archive).unwrap());
    for path in ["工作/日志/今天.txt", "工作/日志/昨天.txt", "other"] {
        writer
            .start_file(path, zip::write::SimpleFileOptions::default())
            .unwrap();
        writer.write_all("轻匣预览".as_bytes()).unwrap();
    }
    writer.finish().unwrap();
    let mut app = Desktop::with_args(&ctx, [archive.into_os_string()].into_iter()).unwrap();
    wait(&ctx, &mut app);
    click(&ctx, &mut app, 291., 70.);
    assert_eq!(app.archive.folder.as_deref(), Some(""));
    assert_eq!(app.archive.visible, [0, 2]);
    app.archive.toggle(0, true);
    assert_eq!(app.archive.selected.len(), 2);
    click(&ctx, &mut app, 160., 188.);
    assert_eq!(app.archive.folder.as_deref(), Some("工作"));
    app.archive.query = "other".into();
    app.archive.filter();
    assert_eq!(app.archive.visible, [2]);
    app.archive.browse(Some("工作/日志".into()));
    assert_eq!(app.archive.visible, [0, 1]);
    frame(&ctx, &mut app, vec![], None);
    click(&ctx, &mut app, 193., 188.);
    click(&ctx, &mut app, 193., 188.);
    wait(&ctx, &mut app);
    assert!(app.inspector.is_some());
    assert_eq!(app.archive.selected.len(), 2);
    assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);
}

#[test]
fn strict_preference_applies_to_quick_and_batch() {
    let ctx = Context::default();
    let d = tempfile::tempdir().unwrap();
    let input = d.path().join("keep");
    fs::write(&input, b"old").unwrap();
    let zip = d.path().join("keep.zip");
    qingbox::create_zip(std::slice::from_ref(&input), &zip, &Progress::default()).unwrap();
    let theme = d.path().join("theme.txt");
    settings::Preferences {
        strict: true,
        ..Default::default()
    }
    .save(&theme.with_file_name("settings.ini"))
    .unwrap();
    let mut app = Desktop::init(
        &ctx,
        ["--extract-folder".into(), zip.clone().into_os_string()].into_iter(),
        Some(theme.clone()),
    )
    .unwrap();
    while app.running.is_some() {
        thread::sleep(Duration::from_millis(10));
        app.poll(&ctx);
    }
    assert!(app.error.as_deref().is_some_and(|m| m.contains("同名")));
    assert!(!d.path().join("keep (2)").exists());
    let commands = frame(&ctx, &mut app, vec![], None);
    assert!(!app.closing && !commands.contains(&ViewportCommand::Close));
    click(&ctx, &mut app, 369., 142.);
    assert!(app.closing);
    let mut app = Desktop::init(&ctx, ["--batch".into()].into_iter(), Some(theme)).unwrap();
    app.batch.add(vec![zip]);
    app.batch.here = true;
    app.batch_start(false);
    wait(&ctx, &mut app);
    assert_eq!(app.batch.summary().failed, 1);
    assert_eq!(fs::read(input).unwrap(), b"old");
}

#[test]
fn quick_password_stays_compact_and_only_retries_the_locked_archive() {
    for batch in [false, true] {
        let ctx = Context::default();
        let d = tempfile::tempdir().unwrap();
        let secret = make_package(d.path(), "private.zip", PackFormat::Zip, Some("sample"));
        let mut args = vec!["--extract-folder".into(), secret.into_os_string()];
        if batch {
            let normal = make_package(d.path(), "plain.tar.gz", PackFormat::TarGz, None);
            args.push(normal.into_os_string());
        }
        let mut app = Desktop::with_args(&ctx, args.into_iter()).unwrap();
        wait(&ctx, &mut app);
        assert!(app.quick_window && !app.closing && app.password_dialog.is_some());
        assert_eq!(d.path().join("plain/payload.txt").is_file(), batch);
        type_and_submit(&ctx, &mut app, "wrong");
        assert!(
            app.password_dialog
                .as_ref()
                .is_some_and(|d| d.retry && d.draft.is_empty())
        );
        assert!(!app.closing && !d.path().join("private").exists());
        type_and_submit(&ctx, &mut app, "sample");
        assert!(app.closing && app.password_dialog.is_none());
        assert!(d.path().join("private/payload.txt").is_file());
        assert!(!d.path().join("plain (2)").exists());
    }
}

#[test]
fn quick_window_sends_close_on_success_and_waits_for_cancel_cleanup() {
    let ctx = Context::default();
    let d = tempfile::tempdir().unwrap();
    let path = make_package(d.path(), "ok.zip", PackFormat::Zip, None);
    let mut app = Desktop::with_args(
        &ctx,
        ["--extract-folder".into(), path.into_os_string()].into_iter(),
    )
    .unwrap();
    let start = Instant::now();
    loop {
        let commands = frame(&ctx, &mut app, vec![], None);
        if commands.contains(&ViewportCommand::Close) {
            assert!(app.running.is_none() && d.path().join("ok/payload.txt").is_file());
            break;
        }
        assert!(start.elapsed() < Duration::from_secs(5));
        thread::sleep(Duration::from_millis(5));
    }
    let input = d.path().join("cancel");
    fs::create_dir(&input).unwrap();
    fs::write(input.join("large.bin"), vec![42; 16 << 20]).unwrap();
    let mut app = Desktop::with_args(
        &ctx,
        ["--zip-folder".into(), input.into_os_string()].into_iter(),
    )
    .unwrap();
    frame(&ctx, &mut app, vec![command(Key::Escape)], None);
    wait(&ctx, &mut app);
    assert!(app.closing && !d.path().join("cancel.zip").exists());
    assert_eq!(fs::read_dir(d.path()).unwrap().count(), 4);
}

#[test]
fn image_preview_reserves_space_inside_the_smallest_window() {
    let ctx = Context::default();
    let mut app = Desktop::with_args(&ctx, std::iter::empty()).unwrap();
    app.inspector = Some(
        inspect::Inspector::decode(
            "预览.png".to_owned(),
            include_bytes!("../../assets/unpack.png"),
        )
        .unwrap(),
    );
    for _ in 0..4 {
        frame(&ctx, &mut app, vec![], None);
    }
    let window = ctx
        .memory(|m| m.area_rect(eframe::egui::Id::new("inspect")))
        .unwrap();
    assert!(
        window.height() >= 282. && window.bottom() <= 500. && window.top() >= 0.,
        "{window:?}"
    );
    assert!(window.left() >= 0. && window.right() <= 680.);
}

#[test]
fn secondary_click_opens_row_menu_without_changing_selection() {
    let ctx = Context::default();
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("menu.zip");
    fs::write(dir.path().join("x.txt"), "item").unwrap();
    qingbox::create_zip(&[dir.path().join("x.txt")], &path, &Progress::default()).unwrap();
    let mut app = Desktop::with_args(&ctx, [path.into_os_string()].into_iter()).unwrap();
    wait(&ctx, &mut app);
    let pos = pos2(206., 154.);
    frame(&ctx, &mut app, vec![Event::PointerMoved(pos)], None);
    let event = |pressed| Event::PointerButton {
        pos,
        pressed,
        button: PointerButton::Secondary,
        modifiers: Modifiers::NONE,
    };
    frame(
        &ctx,
        &mut app,
        vec![event(true), event(false), Event::PointerGone],
        None,
    );
    frame(&ctx, &mut app, vec![], None);
    assert!(eframe::egui::Popup::is_any_open(&ctx));
    assert_eq!(app.archive.context_at, Some(pos));
    assert!(app.archive.selected.is_empty());
    assert!(app.running.is_none());
    click(&ctx, &mut app, 246., 170.);
    wait(&ctx, &mut app);
    assert!(app.inspector.is_some());
    assert!(app.finished.is_none());
}
