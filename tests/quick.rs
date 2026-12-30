use qingbox::{Action, Progress, create_zip, process};
use std::fs;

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
