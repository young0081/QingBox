use qingbox::{
    Action, PackFormat, Progress, ReadOptions, create_archive_with_password, needs_password,
    process, process_with,
};
use std::{collections::HashSet, fs, io::Write, path::Path};

fn cabinet(file: &Path, names: &[&str]) {
    let mut builder = cab::CabinetBuilder::new();
    let folder = builder.add_folder(cab::CompressionType::MsZip);
    for &path in names {
        folder.add_file(path);
    }
    builder
        .add_folder(cab::CompressionType::None)
        .add_file("plain.bin");
    let mut out = builder.build(fs::File::create(file).unwrap()).unwrap();
    while let Some(mut dest) = out.next_file().unwrap() {
        let name = dest.file_name().to_owned();
        if name != "empty" {
            dest.write_all(name.repeat(3000).as_bytes()).unwrap();
        }
    }
    out.finish().unwrap();
}

#[test]
fn cab_identifies_content_and_preserves_paths_empty_items_and_selection() {
    let d = tempfile::tempdir().unwrap();
    let file = d.path().join("example.data");
    cabinet(&file, &["文件夹/中文.txt", "empty", r"nested\doc.txt"]);
    let listing = process(&file, Action::List, &Progress::default()).unwrap();
    assert_eq!(listing.format, "CAB");
    assert_eq!(listing.entries.len(), 4);
    process(&file, Action::Test, &Progress::default()).unwrap();
    let out = process(&file, Action::Extract(d.path()), &Progress::default())
        .unwrap()
        .output
        .unwrap();
    assert_eq!(fs::metadata(out.join("empty")).unwrap().len(), 0);
    assert_eq!(
        fs::read_to_string(out.join("文件夹/中文.txt")).unwrap(),
        "文件夹/中文.txt".repeat(3000)
    );
    assert_eq!(
        fs::read_to_string(out.join("plain.bin")).unwrap(),
        "plain.bin".repeat(3000)
    );
    let progress = Progress::default();
    let chosen = HashSet::from(["nested/doc.txt".to_string()]);
    let only = process_with(
        &file,
        Action::Extract(d.path()),
        &progress,
        ReadOptions {
            selected: Some(&chosen),
            ..Default::default()
        },
    )
    .unwrap()
    .output
    .unwrap();
    assert_eq!(fs::read_dir(&only).unwrap().count(), 1);
    assert_eq!(
        fs::read_to_string(only.join("nested/doc.txt")).unwrap(),
        r"nested\doc.txt".repeat(3000)
    );
    assert_eq!(progress.bytes(), 42_000);
}

#[test]
fn cab_rejects_invalid_names_split_sets_and_truncation_without_publishing() {
    let d = tempfile::tempdir().unwrap();
    let file = d.path().join("reject.cab");
    for path in ["../bad", "NUL", "folder/file:extra", "PLAIN.BIN"] {
        cabinet(&file, &["first", path]);
        assert!(
            process(&file, Action::Extract(d.path()), &Progress::default()).is_err(),
            "{path}"
        );
        assert_eq!(fs::read_dir(d.path()).unwrap().count(), 1);
    }
    cabinet(&file, &["good"]);
    let raw = fs::read(&file).unwrap();
    let mut split = raw.clone();
    split[30] |= 2;
    let mut damaged = raw.clone();
    let end = damaged.len() - 1;
    damaged[end] ^= 1;
    for bytes in [&split[..], &raw[..15], &raw[..raw.len() - 10], &damaged[..]] {
        fs::write(&file, bytes).unwrap();
        assert!(process(&file, Action::Extract(d.path()), &Progress::default()).is_err());
        assert_eq!(fs::read_dir(d.path()).unwrap().count(), 1);
    }
}

#[test]
fn encrypted_zip_writer_requires_password_for_every_file() {
    let d = tempfile::tempdir().unwrap();
    let src = d.path().join("input");
    fs::create_dir(&src).unwrap();
    fs::write(src.join("one.txt"), b"first").unwrap();
    fs::write(src.join("empty.txt"), b"").unwrap();
    for (i, fmt) in PackFormat::ALL
        .into_iter()
        .filter(|fmt| fmt.is_zip())
        .enumerate()
    {
        let output = d.path().join(format!("encrypted-{i}.zip"));
        create_archive_with_password(
            std::slice::from_ref(&src),
            &output,
            fmt,
            &Progress::default(),
            Some("示例密码"),
        )
        .unwrap();
        let archive = zip::ZipArchive::new(fs::File::open(&output).unwrap()).unwrap();
        for n in 0..archive.len() {
            let item = archive.by_index_data(n).unwrap();
            assert!(item.is_dir() || item.encrypted());
        }
        let count = fs::read_dir(d.path()).unwrap().count();
        for password in [None, Some("incorrect")] {
            let err = process_with(
                &output,
                Action::Extract(d.path()),
                &Progress::default(),
                ReadOptions {
                    password,
                    ..Default::default()
                },
            )
            .unwrap_err();
            assert!(needs_password(&err));
            assert_eq!(fs::read_dir(d.path()).unwrap().count(), count);
        }
        let out = process_with(
            &output,
            Action::Extract(d.path()),
            &Progress::default(),
            ReadOptions {
                password: Some("示例密码"),
                ..Default::default()
            },
        )
        .unwrap()
        .output
        .unwrap();
        assert_eq!(fs::read(out.join("input/one.txt")).unwrap(), b"first");
        assert_eq!(fs::read(out.join("input/empty.txt")).unwrap(), b"");
    }
}

#[test]
fn encrypted_writer_never_silently_falls_back_to_unprotected_output() {
    let d = tempfile::tempdir().unwrap();
    let src = d.path().join("empty-folder");
    fs::create_dir(&src).unwrap();
    let out = d.path().join("new.zip");
    for (fmt, pass) in [
        (PackFormat::Seven, "sample"),
        (PackFormat::Zip, ""),
        (PackFormat::Zip, "sample"),
    ] {
        assert!(
            create_archive_with_password(
                std::slice::from_ref(&src),
                &out,
                fmt,
                &Progress::default(),
                Some(pass)
            )
            .is_err()
        );
        assert_eq!(fs::read_dir(d.path()).unwrap().count(), 1);
    }
}
