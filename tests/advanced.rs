use qingbox::{
    Action, PackFormat, Progress, ReadOptions, ZipEncoding, create_archive, needs_password,
    process, process_with,
};
use std::{collections::HashSet, fs, io::Write, path::Path};
use tempfile::tempdir;
use zip::{ZipWriter, write::SimpleFileOptions};

fn selected(
    file: &Path,
    name: &str,
    parent: &Path,
    progress: &Progress,
) -> anyhow::Result<qingbox::Report> {
    process_with(
        file,
        Action::Extract(parent),
        progress,
        ReadOptions {
            selected: Some(&HashSet::from([name.to_owned()])),
            ..Default::default()
        },
    )
}

#[test]
fn roundtrip_all_writers_select_one_and_preserve_empty_items() {
    let d = tempdir().unwrap();
    let root = d.path().join("测试");
    fs::create_dir_all(root.join("empty")).unwrap();
    fs::write(root.join("零字节"), []).unwrap();
    let content = "a这是一段可重复的内容".repeat(16_000);
    fs::write(root.join("a.txt"), &content).unwrap();
    fs::write(root.join("b.txt"), b"other").unwrap();
    for (i, fmt) in PackFormat::ALL.into_iter().enumerate() {
        let archive = d.path().join(format!("q{i}{}", fmt.suffix()));
        let p = Progress::default();
        create_archive(std::slice::from_ref(&root), &archive, fmt, &p).unwrap();
        assert_eq!(p.bytes(), content.len() as u64 + 5);
        let listing = process(&archive, Action::List, &Progress::default()).unwrap();
        assert_eq!(listing.entries.len(), 5, "{fmt:?}");
        process(&archive, Action::Test, &Progress::default()).unwrap();
        let out = process(&archive, Action::Extract(d.path()), &Progress::default())
            .unwrap()
            .output
            .unwrap()
            .join("测试");
        assert!(out.join("empty").is_dir());
        assert_eq!(fs::read(out.join("零字节")).unwrap(), b"");
        assert_eq!(fs::read_to_string(out.join("a.txt")).unwrap(), content);
        let p = Progress::default();
        let subset = selected(&archive, "测试/b.txt", d.path(), &p)
            .unwrap()
            .output
            .unwrap()
            .join("测试");
        assert_eq!(fs::read_dir(&subset).unwrap().count(), 1);
        assert_eq!(fs::read(subset.join("b.txt")).unwrap(), b"other");
        if matches!(
            fmt,
            PackFormat::Zip | PackFormat::ZipStandard | PackFormat::ZipStore
        ) {
            assert_eq!(p.bytes(), 5);
        }
        let count = fs::read_dir(d.path()).unwrap().count();
        assert!(selected(&archive, "absent", d.path(), &Progress::default()).is_err());
        assert_eq!(fs::read_dir(d.path()).unwrap().count(), count);
    }
}

#[test]
fn zip_manual_encoding_applies_to_listing_and_written_paths() {
    let d = tempdir().unwrap();
    let input = d.path().join("old.zip");
    let mut zip = ZipWriter::new(fs::File::create(&input).unwrap());
    zip.start_file("abcd.txt", SimpleFileOptions::default())
        .unwrap();
    zip.write_all(b"sample").unwrap();
    zip.start_file("保留原文.txt", SimpleFileOptions::default())
        .unwrap();
    zip.finish().unwrap();
    let mut data = fs::read(&input).unwrap();
    let (gbk, _, _) = encoding_rs::GBK.encode("中文");
    for i in 0..data.len() - 4 {
        if &data[i..i + 4] == b"abcd" {
            data[i..i + 4].copy_from_slice(&gbk);
        }
    }
    fs::write(&input, data).unwrap();
    let options = ReadOptions {
        encoding: ZipEncoding::Gbk,
        ..Default::default()
    };
    let report = process_with(&input, Action::List, &Progress::default(), options).unwrap();
    assert_eq!(report.entries[0].name, "中文.txt");
    assert_eq!(report.entries[1].name, "保留原文.txt");
    let out = process_with(
        &input,
        Action::Extract(d.path()),
        &Progress::default(),
        options,
    )
    .unwrap()
    .output
    .unwrap();
    assert_eq!(fs::read(out.join("中文.txt")).unwrap(), b"sample");
}

#[test]
fn zip_password_is_only_needed_for_selected_encrypted_payloads() {
    let d = tempdir().unwrap();
    let input = d.path().join("sample.zip");
    let mut zip = ZipWriter::new(fs::File::create(&input).unwrap());
    zip.start_file("open.txt", SimpleFileOptions::default())
        .unwrap();
    zip.write_all(b"public").unwrap();
    zip.start_file(
        "private.txt",
        SimpleFileOptions::default().with_aes_encryption(zip::AesMode::Aes256, "测试口令"),
    )
    .unwrap();
    zip.write_all(b"private").unwrap();
    zip.finish().unwrap();
    process(&input, Action::List, &Progress::default()).unwrap();
    let first = selected(&input, "open.txt", d.path(), &Progress::default())
        .unwrap()
        .output
        .unwrap();
    assert!(!first.join("private.txt").exists());
    for password in [None, Some("bad")] {
        let error = process_with(
            &input,
            Action::Extract(d.path()),
            &Progress::default(),
            ReadOptions {
                password,
                ..Default::default()
            },
        )
        .unwrap_err();
        assert!(needs_password(&error), "{error:#}");
        assert_eq!(fs::read_dir(d.path()).unwrap().count(), 2);
    }
    let out = process_with(
        &input,
        Action::Extract(d.path()),
        &Progress::default(),
        ReadOptions {
            password: Some("测试口令"),
            ..Default::default()
        },
    )
    .unwrap()
    .output
    .unwrap();
    assert_eq!(fs::read(out.join("private.txt")).unwrap(), b"private");
}

#[test]
fn zstd_stream_and_missing_trailer() {
    let d = tempdir().unwrap();
    let input = d.path().join("file.txt.zst");
    let mut zst = zstd::stream::encode_all(b"hello".as_slice(), 3).unwrap();
    fs::write(&input, &zst).unwrap();
    let out = process(&input, Action::Extract(d.path()), &Progress::default())
        .unwrap()
        .output
        .unwrap();
    assert_eq!(fs::read(out.join("file.txt")).unwrap(), b"hello");
    zst.pop();
    fs::write(&input, &zst).unwrap();
    assert!(process(&input, Action::Test, &Progress::default()).is_err());
}

#[test]
fn tiny_byte_volumes_span_headers_and_fail_closed_on_missing_part() {
    for fmt in [PackFormat::ZipStore, PackFormat::Seven] {
        let d = tempdir().unwrap();
        let file = d.path().join("a.bin");
        let content = (0..250).collect::<Vec<u8>>();
        fs::write(&file, &content).unwrap();
        let archive = d.path().join(format!("full{}", fmt.suffix()));
        create_archive(&[file], &archive, fmt, &Progress::default()).unwrap();
        let first = d.path().join(format!("parts{}.001", fmt.suffix()));
        for (i, bytes) in fs::read(&archive).unwrap().chunks(9).enumerate() {
            fs::write(first.with_extension(format!("{:03}", i + 1)), bytes).unwrap();
        }
        let dest = process(&first, Action::Extract(d.path()), &Progress::default())
            .unwrap()
            .output
            .unwrap();
        assert_eq!(dest, d.path().join("parts"));
        assert_eq!(fs::read(dest.join("a.bin")).unwrap(), content);
        fs::remove_file(first.with_extension("003")).unwrap();
        let count = fs::read_dir(d.path()).unwrap().count();
        assert!(process(&first, Action::Extract(d.path()), &Progress::default()).is_err());
        assert_eq!(fs::read_dir(d.path()).unwrap().count(), count);
    }
}

#[cfg(windows)]
#[test]
fn windows_preserves_download_zone_without_disclosing_urls() {
    let d = tempdir().unwrap();
    let file = d.path().join("text.txt");
    fs::write(&file, b"data").unwrap();
    let zip = d.path().join("sample.zip");
    create_archive(&[file], &zip, PackFormat::Zip, &Progress::default()).unwrap();
    let marker = "[ZoneTransfer]\r\nZoneId=3\r\nHostUrl=https://example.invalid/private\r\n";
    fs::write(d.path().join("sample.zip:Zone.Identifier"), marker).unwrap();
    let output = process(&zip, Action::Extract(d.path()), &Progress::default())
        .unwrap()
        .output
        .unwrap();
    assert_eq!(
        fs::read_to_string(output.join("text.txt:Zone.Identifier")).unwrap(),
        "[ZoneTransfer]\r\nZoneId=3\r\n"
    );
    assert_eq!(
        fs::read_to_string(d.path().join("sample.zip:Zone.Identifier")).unwrap(),
        marker
    );
}

#[test]
fn legacy_unflagged_zip_names_are_decoded_before_path_checks() {
    for (choice, enc, name) in [
        (ZipEncoding::Utf8, encoding_rs::UTF_8, "中文"),
        (ZipEncoding::Gbk, encoding_rs::GBK, "文件"),
        (ZipEncoding::Big5, encoding_rs::BIG5, "檔案"),
        (ZipEncoding::ShiftJis, encoding_rs::SHIFT_JIS, "表"),
    ] {
        let d = tempdir().unwrap();
        let file = d.path().join("names.zip");
        let (raw, _, error) = enc.encode(name);
        assert!(!error);
        let placeholder = "Q".repeat(raw.len());
        let mut zip = ZipWriter::new(fs::File::create(&file).unwrap());
        zip.start_file(&placeholder, SimpleFileOptions::default())
            .unwrap();
        zip.write_all(b"data").unwrap();
        zip.finish().unwrap();
        let mut data = fs::read(&file).unwrap();
        // 两处名称均保留原有的未标记状态。
        let central = data.windows(4).position(|v| v == b"PK\x01\x02").unwrap();
        for start in [30, central + 46] {
            data[start..start + raw.len()].copy_from_slice(&raw);
        }
        fs::write(&file, data).unwrap();
        let out = process_with(
            &file,
            Action::Extract(d.path()),
            &Progress::default(),
            ReadOptions {
                encoding: choice,
                ..Default::default()
            },
        )
        .unwrap()
        .output
        .unwrap();
        assert_eq!(fs::read(out.join(name)).unwrap(), b"data");
    }
}

#[test]
fn selected_extraction_keeps_checks_on_other_names() {
    let dir = tempdir().unwrap();
    let file = dir.path().join("invalid.zip");
    let mut zip = ZipWriter::new(fs::File::create(&file).unwrap());
    for name in ["ok.txt", "../outside"] {
        zip.start_file(name, SimpleFileOptions::default()).unwrap();
        zip.write_all(b"entry").unwrap();
    }
    zip.finish().unwrap();
    assert!(selected(&file, "ok.txt", dir.path(), &Progress::default()).is_err());
    assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);
}

#[test]
fn all_writers_keep_original_files_after_duplicate_or_cancel() {
    for fmt in PackFormat::ALL {
        let dir = tempdir().unwrap();
        let file = dir.path().join("original");
        fs::write(&file, b"keep me").unwrap();
        let out = dir.path().join(format!("archive{}", fmt.suffix()));
        assert!(
            create_archive(
                &[file.clone(), file.clone()],
                &out,
                fmt,
                &Progress::default()
            )
            .is_err()
        );
        let p = Progress::default();
        p.cancel();
        assert!(create_archive(std::slice::from_ref(&file), &out, fmt, &p).is_err());
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);
        fs::write(&out, b"prior").unwrap();
        assert!(create_archive(&[file], &out, fmt, &Progress::default()).is_err());
        assert_eq!(fs::read(out).unwrap(), b"prior");
    }
}
