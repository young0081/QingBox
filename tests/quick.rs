use qingbox::{Action, Progress, create_zip, process};
use std::fs;

#[test]
fn quick_progress_uses_actual_nested_file_sizes_in_both_directions() {
    let dir = tempfile::tempdir().unwrap();
    let folder = dir.path().join("示例");
    fs::create_dir_all(folder.join("子目录")).unwrap();
    fs::write(folder.join("one.txt"), b"abc").unwrap();
    fs::write(folder.join("子目录/two.txt"), b"12345").unwrap();
    let pack = Progress::default();
    let archive = qingbox::zip_folder(&folder, false, &pack).unwrap();
    let unpack = Progress::default();
    process(&archive, Action::Extract(dir.path()), &unpack).unwrap();
    for progress in [pack, unpack] {
        assert_eq!(progress.total_bytes(), Some(8));
        assert_eq!(progress.bytes(), 8);
    }
}

#[test]
fn quick_seven_respects_strict_mode_and_cancellation() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("main.rs");
    fs::write(&file, b"input").unwrap();
    let existing = dir.path().join("main.rs.7z");
    fs::write(&existing, b"keep").unwrap();
    let p = Progress::default();
    assert!(qingbox::seven_item(&file, true, &p).is_err());
    p.cancel();
    assert!(qingbox::seven_item(&file, false, &p).is_err());
    assert_eq!(fs::read(existing).unwrap(), b"keep");
    assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 2);
}

#[test]
fn quick_zip_keeps_existing_paths_and_obeys_strict_mode() {
    let dir = tempfile::tempdir().unwrap();
    let folder = dir.path().join("空目录.tar");
    fs::create_dir(&folder).unwrap();
    let existing = dir.path().join("空目录.tar.zip");
    fs::write(&existing, b"keep").unwrap();
    let p = Progress::default();
    assert!(qingbox::zip_folder(&folder, true, &p).is_err());
    assert!(qingbox::zip_folder(&existing, false, &p).is_err());
    fs::create_dir(dir.path().join("空目录.tar (2).zip")).unwrap();
    let zip = qingbox::zip_folder(&folder, false, &p).unwrap();
    assert_eq!(zip, dir.path().join("空目录.tar (3).zip"));
    assert_eq!(fs::read(&existing).unwrap(), b"keep");
    assert_eq!(
        qingbox::intended_folder(&existing, dir.path(), true).unwrap(),
        folder
    );
    process(&zip, Action::Test, &p).unwrap();
    p.cancel();
    assert!(qingbox::zip_folder(&folder, false, &p).is_err());
    assert!(!dir.path().join("空目录.tar (4).zip").exists());
}

#[test]
fn here_renames_top_level_collisions_independently_and_never_merges() {
    let d = tempfile::tempdir().unwrap();
    let src = d.path().join("src");
    let folder = src.join("项目");
    fs::create_dir_all(&folder).unwrap();
    fs::write(folder.join("new.txt"), b"added").unwrap();
    let file = src.join("测试 & 100%.txt");
    fs::write(&file, b"new").unwrap();
    let archive = d.path().join("sample.zip");
    create_zip(&[folder, file], &archive, &Progress::default()).unwrap();
    let existing = d.path().join("项目");
    fs::create_dir(&existing).unwrap();
    fs::write(existing.join("old.txt"), b"old").unwrap();
    let original = d.path().join("测试 & 100%.txt");
    fs::write(&original, b"original").unwrap();
    assert!(process(&archive, Action::Here(d.path(), true), &Progress::default()).is_err());
    assert!(!d.path().join("项目 (2)").exists());
    let out = process(
        &archive,
        Action::Here(d.path(), false),
        &Progress::default(),
    )
    .unwrap();
    assert_eq!(out.output.as_deref(), Some(d.path()));
    assert_eq!(fs::read(original).unwrap(), b"original");
    assert_eq!(
        fs::read(d.path().join("测试 & 100% (2).txt")).unwrap(),
        b"new"
    );
    assert_eq!(
        fs::read(d.path().join("项目 (2)/new.txt")).unwrap(),
        b"added"
    );
    assert_eq!(fs::read_dir(existing).unwrap().count(), 1);
    assert!(fs::read_dir(d.path()).unwrap().all(|e| {
        !e.unwrap()
            .file_name()
            .to_string_lossy()
            .starts_with(".qingbox-")
    }));
}

#[test]
fn strict_folder_rejects_duplicates_before_publication() {
    let d = tempfile::tempdir().unwrap();
    let file = d.path().join("keep");
    fs::write(&file, b"original").unwrap();
    let archive = d.path().join("keep.zip");
    create_zip(std::slice::from_ref(&file), &archive, &Progress::default()).unwrap();
    assert!(
        process(
            &archive,
            Action::ExtractStrict(d.path()),
            &Progress::default()
        )
        .is_err()
    );
    assert_eq!(fs::read(file).unwrap(), b"original");
    assert_eq!(fs::read_dir(d.path()).unwrap().count(), 2);
}
