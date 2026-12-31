//! Optional local interoperability tests. The desktop executable does not launch these tools.
use qingbox::{
    Action, PackFormat, Progress, ReadOptions, create_archive, create_zip, needs_password, process,
    process_with,
};
use std::{fs, path::Path, process::Command};
use tempfile::tempdir;

fn run(tool: &str, cwd: &Path, args: &[&str]) {
    let result = Command::new(tool)
        .current_dir(cwd)
        .args(args)
        .output()
        .unwrap();
    assert!(
        result.status.success(),
        "{tool} {args:?}: {}",
        String::from_utf8_lossy(&result.stderr)
    );
}

#[test]
#[ignore = "requires a local 7-Zip and Windows tar"]
fn external_formats() {
    let seven = std::env::var("QINGBOX_7Z").unwrap();
    let dir = tempdir().unwrap();
    let cwd = dir.path();
    fs::create_dir_all(cwd.join("输入/空目录")).unwrap();
    let content = "中文样本和普通 English 文本\n".repeat(2000);
    fs::write(cwd.join("输入/说明.txt"), &content).unwrap();
    fs::write(cwd.join("输入/second.txt"), b"checking solid blocks").unwrap();
    run("tar.exe", cwd, &["-cf", "test.tar", "输入"]);
    for ext in ["zip", "7z"] {
        run(&seven, cwd, &["a", &format!("test.{ext}"), "输入"]);
    }
    for ext in ["gz", "bz2", "xz"] {
        for name in ["test.tar", "输入/说明.txt"] {
            let base = Path::new(name).file_name().unwrap().to_str().unwrap();
            run(&seven, cwd, &["a", &format!("{base}.{ext}"), name]);
        }
    }
    for file in [
        "test.zip",
        "test.7z",
        "test.tar",
        "test.tar.gz",
        "test.tar.bz2",
        "test.tar.xz",
        "说明.txt.gz",
        "说明.txt.bz2",
        "说明.txt.xz",
    ] {
        let input = cwd.join(file);
        let list = process(&input, Action::List, &Progress::default()).unwrap();
        println!("{file} -> {} / {}", list.format, list.entries.len());
        process(&input, Action::Test, &Progress::default()).unwrap();
        let output = process(&input, Action::Extract(cwd), &Progress::default())
            .unwrap()
            .output
            .unwrap();
        let text = if file.starts_with("test") {
            assert!(output.join("输入/空目录").is_dir());
            assert_eq!(
                fs::read(output.join("输入/second.txt")).unwrap(),
                b"checking solid blocks"
            );
            output.join("输入/说明.txt")
        } else {
            output.join("说明.txt")
        };
        assert_eq!(fs::read_to_string(text).unwrap(), content);
    }
    create_zip(
        &[cwd.join("输入")],
        &cwd.join("qingbox.zip"),
        &Progress::default(),
    )
    .unwrap();
    run(&seven, cwd, &["t", "qingbox.zip"]);
    fs::create_dir(cwd.join("tar-check")).unwrap();
    run("tar.exe", cwd, &["-xf", "qingbox.zip", "-C", "tar-check"]);
    assert_eq!(
        fs::read_to_string(cwd.join("tar-check/输入/说明.txt")).unwrap(),
        content
    );
}

#[test]
#[ignore = "uses local rars test fixtures and 7-Zip as reference"]
fn rar_fixtures() {
    let seven = std::env::var("QINGBOX_7Z").unwrap();
    let fixtures = std::env::var("QINGBOX_RAR_FIXTURES").unwrap();
    for file in [
        "rar15_40/rar420/ext_time_rar420.rar",
        "rar50/solid.rar",
        "golden/stored_rar50.rar",
    ] {
        let src = Path::new(&fixtures).join(file);
        let dir = tempdir().unwrap();
        let cwd = dir.path();
        let input = cwd.join("test.rar");
        fs::copy(&src, &input).unwrap();
        run(&seven, cwd, &["x", "test.rar", "-oreference"]);
        let listing = process(&input, Action::List, &Progress::default()).unwrap();
        process(&input, Action::Test, &Progress::default()).unwrap();
        let result = process(&input, Action::Extract(cwd), &Progress::default())
            .unwrap()
            .output
            .unwrap();
        println!("{file} -> {} entries", listing.entries.len());
        assert!(!listing.entries.is_empty());
        for item in listing.entries.iter().filter(|e| !e.directory) {
            assert_eq!(
                fs::read(result.join(&item.name)).unwrap(),
                fs::read(cwd.join("reference").join(&item.name)).unwrap()
            );
        }
        let item = listing.entries.iter().rfind(|e| !e.directory).unwrap();
        let selected = std::collections::HashSet::from([item.name.clone()]);
        let subset = process_with(
            &input,
            Action::Extract(cwd),
            &Progress::default(),
            ReadOptions {
                selected: Some(&selected),
                ..Default::default()
            },
        )
        .unwrap()
        .output
        .unwrap();
        assert_eq!(
            fs::read(subset.join(&item.name)).unwrap(),
            fs::read(result.join(&item.name)).unwrap()
        );
    }
}

#[test]
#[ignore = "uses local 7-Zip and Windows tar to read new output formats"]
fn check_writers_with_independent_tools() {
    let seven = std::env::var("QINGBOX_7Z").unwrap();
    let dir = tempdir().unwrap();
    let cwd = dir.path();
    let source = cwd.join("资料");
    fs::create_dir_all(source.join("空目录")).unwrap();
    fs::write(source.join("说明.txt"), "导出测试").unwrap();
    fs::write(source.join("empty.bin"), []).unwrap();
    for (i, fmt) in PackFormat::ALL.into_iter().enumerate() {
        let file = format!("pack{i}{}", fmt.suffix());
        let folder = format!("out{i}");
        create_archive(
            std::slice::from_ref(&source),
            &cwd.join(&file),
            fmt,
            &Progress::default(),
        )
        .unwrap();
        fs::create_dir(cwd.join(&folder)).unwrap();
        if matches!(
            fmt,
            PackFormat::Zip | PackFormat::ZipStandard | PackFormat::ZipStore | PackFormat::Seven
        ) {
            run(&seven, cwd, &["x", &file, &format!("-o{folder}")]);
        } else {
            run("tar.exe", cwd, &["-xf", &file, "-C", &folder]);
        }
        let out = cwd.join(folder).join("资料");
        assert_eq!(
            fs::read_to_string(out.join("说明.txt")).unwrap(),
            "导出测试"
        );
        assert!(out.join("空目录").is_dir());
        assert_eq!(fs::read(out.join("empty.bin")).unwrap(), b"");
        println!("verified {file}");
    }
}

#[test]
#[ignore = "uses local 7-Zip to generate encrypted archives and actual split volumes"]
fn encrypted_and_numbered_archives() {
    let seven = std::env::var("QINGBOX_7Z").unwrap();
    let dir = tempdir().unwrap();
    let cwd = dir.path();
    let data: Vec<u8> = (0..=255).cycle().take(30000).collect();
    fs::write(cwd.join("data.bin"), &data).unwrap();
    for (file, method) in [
        ("secret.zip", "-mem=AES256"),
        ("classic.zip", "-mem=ZipCrypto"),
        ("headers.7z", "-mhe=on"),
        ("content.7z", "-mhe=off"),
    ] {
        run(&seven, cwd, &["a", file, "-ppassword", method, "data.bin"]);
        let src = cwd.join(file);
        for password in [None, Some("incorrect")] {
            let err = process_with(
                &src,
                Action::Test,
                &Progress::default(),
                ReadOptions {
                    password,
                    ..Default::default()
                },
            )
            .unwrap_err();
            assert!(needs_password(&err), "{file} -> {err:#}");
        }
        let dest = process_with(
            &src,
            Action::Extract(cwd),
            &Progress::default(),
            ReadOptions {
                password: Some("password"),
                ..Default::default()
            },
        )
        .unwrap()
        .output
        .unwrap();
        assert_eq!(fs::read(dest.join("data.bin")).unwrap(), data);
        println!("verified {file}");
    }
    for file in ["sample.7z", "sample.zip"] {
        run(&seven, cwd, &["a", file, "-mx=0", "-v4k", "data.bin"]);
        let first = cwd.join(format!("{file}.001"));
        let dest = process(&first, Action::Extract(cwd), &Progress::default())
            .unwrap()
            .output
            .unwrap();
        assert_eq!(fs::read(dest.join("data.bin")).unwrap(), data);
        println!("verified {file}.001");
    }
}

#[test]
#[ignore = "uses rars bundled password and volume samples and 7-Zip as reference"]
fn rar_password_and_volume_sets() {
    let seven = std::env::var("QINGBOX_7Z").unwrap();
    let fixtures = std::env::var("QINGBOX_RAR_FIXTURES").unwrap();
    for file in [
        "rar50/multivol.part1.rar",
        "rar50/solid_multivol.part01.rar",
        "rar15_40/rar300/multivol_newnaming_rar300.part01.rar",
        "rar15_40/encrypted/rar4_password.rar",
        "rar15_40/encrypted/rar4_header_encrypted.rar",
        "rar50/header_encrypted.rar",
        "rar50/encrypted_multivol.part1.rar",
    ] {
        let input = Path::new(&fixtures).join(file);
        let dir = tempdir().unwrap();
        let cwd = dir.path();
        run(
            &seven,
            cwd,
            &["x", input.to_str().unwrap(), "-ppassword", "-oreference"],
        );
        let encrypted = file.contains("encrypted");
        if encrypted {
            let err = process(&input, Action::Test, &Progress::default()).unwrap_err();
            assert!(needs_password(&err), "{file} -> {err:#}");
        }
        let options = ReadOptions {
            password: encrypted.then_some("password"),
            ..Default::default()
        };
        let list = process_with(&input, Action::List, &Progress::default(), options)
            .unwrap_or_else(|e| panic!("{file}: {e:#}"));
        assert!(!list.entries.is_empty());
        let out = process_with(&input, Action::Extract(cwd), &Progress::default(), options)
            .unwrap_or_else(|e| panic!("{file}: {e:#}"))
            .output
            .unwrap();
        for item in list.entries.iter().filter(|e| !e.directory) {
            assert_eq!(
                fs::read(out.join(&item.name)).unwrap(),
                fs::read(cwd.join("reference").join(&item.name)).unwrap()
            );
        }
        println!("verified {file}");
    }
}

#[test]
#[ignore = "uses the Windows makecab utility to generate CAB reference samples"]
fn read_windows_cabinets() {
    let d = tempdir().unwrap();
    let cwd = d.path();
    let data = b"QingBox CAB sample content - cross block\n".repeat(4096);
    fs::write(cwd.join("content.txt"), &data).unwrap();
    for method in ["MSZIP", "LZX"] {
        let name = format!("external-{method}.cab");
        run(
            "makecab.exe",
            cwd,
            &[
                "/D",
                &format!("CompressionType={method}"),
                "content.txt",
                &name,
            ],
        );
        let input = cwd.join(&name);
        let cab = cab::Cabinet::new(fs::File::open(&input).unwrap()).unwrap();
        let compression = cab.folder_entries().next().unwrap().compression_type();
        assert!(matches!(
            (method, compression),
            ("MSZIP", cab::CompressionType::MsZip) | ("LZX", cab::CompressionType::Lzx(_))
        ));
        assert!(cab.get_file_entry("content.txt").is_some());
        let list = process(&input, Action::List, &Progress::default()).unwrap();
        assert_eq!(list.format, "CAB");
        assert_eq!(list.entries.len(), 1);
        process(&input, Action::Test, &Progress::default()).unwrap();
        let selected = std::collections::HashSet::from([String::from("content.txt")]);
        let out = process_with(
            &input,
            Action::Extract(cwd),
            &Progress::default(),
            ReadOptions {
                selected: Some(&selected),
                ..Default::default()
            },
        )
        .unwrap()
        .output
        .unwrap();
        assert_eq!(fs::read(out.join("content.txt")).unwrap(), data);
        println!("verified {name}");
    }
}

#[test]
#[ignore = "uses 7-Zip to read AES-256 ZIP output"]
fn encrypted_zip_writers() {
    let seven = std::env::var("QINGBOX_7Z").unwrap();
    let d = tempdir().unwrap();
    let root = d.path().join("资料");
    fs::create_dir_all(root.join("空目录")).unwrap();
    fs::write(root.join("test.txt"), b"payload").unwrap();
    fs::write(root.join("empty"), []).unwrap();
    for (i, fmt) in PackFormat::ALL
        .into_iter()
        .filter(|fmt| fmt.is_zip())
        .enumerate()
    {
        let file = format!("archive-{i}.zip");
        let output = d.path().join(&file);
        qingbox::create_archive_with_password(
            std::slice::from_ref(&root),
            &output,
            fmt,
            &Progress::default(),
            Some("demo-pass"),
        )
        .unwrap();
        assert!(needs_password(
            &process(&output, Action::Test, &Progress::default()).unwrap_err()
        ));
        run(
            &seven,
            d.path(),
            &["x", &file, "-pdemo-pass", &format!("-oout-{i}")],
        );
        let folder = d.path().join(format!("out-{i}/资料"));
        assert!(folder.join("空目录").is_dir());
        assert_eq!(fs::read(folder.join("test.txt")).unwrap(), b"payload");
        assert!(fs::read(folder.join("empty")).unwrap().is_empty());
        println!("verified {:?} AES-256 -> 7-Zip", fmt);
    }
}

#[test]
#[ignore = "requires local 7-Zip"]
fn qingbox_encrypted_volumes_in_seven_zip() {
    let seven = std::env::var("QINGBOX_7Z").unwrap();
    let dir = tempdir().unwrap();
    let source = dir.path().join("中文材料.txt");
    let payload: Vec<u8> = (0..100_000u32).flat_map(u32::to_le_bytes).collect();
    fs::write(&source, &payload).unwrap();
    for format in [PackFormat::Seven, PackFormat::Zip] {
        let file = format!("demo{}", format.suffix());
        let first = qingbox::create_with_options(
            std::slice::from_ref(&source),
            &dir.path().join(&file),
            format,
            &Progress::default(),
            Some("sample-pass"),
            Some(4096),
        )
        .unwrap();
        assert!(first.with_extension("002").is_file());
        if format == PackFormat::Seven {
            let error = process(&first, Action::List, &Progress::default()).unwrap_err();
            assert!(needs_password(&error), "{error:?}");
        }
        process_with(
            &first,
            Action::Test,
            &Progress::default(),
            ReadOptions {
                password: Some("sample-pass"),
                ..Default::default()
            },
        )
        .unwrap();
        let target = format!("verify-{format:?}");
        run(
            &seven,
            dir.path(),
            &[
                "x",
                &format!("{file}.001"),
                "-psample-pass",
                &format!("-o{target}"),
            ],
        );
        assert_eq!(
            fs::read(dir.path().join(target).join("中文材料.txt")).unwrap(),
            payload
        );
    }
}

#[test]
#[ignore = "requires local 7-Zip"]
fn encrypted_mixed_batches_and_large_streams() {
    let seven = std::env::var("QINGBOX_7Z").unwrap();
    let d = tempdir().unwrap();
    let root = d.path();
    let big = b"abc/1234".repeat((1 << 20) + 777);
    let inputs = ["before", "large", "empty", "folder", "after"].map(|n| root.join(n));
    fs::write(&inputs[0], b"one").unwrap();
    fs::write(&inputs[1], &big).unwrap();
    fs::write(&inputs[2], []).unwrap();
    fs::create_dir(&inputs[3]).unwrap();
    fs::write(&inputs[4], b"two").unwrap();
    for format in [PackFormat::Seven, PackFormat::Zip, PackFormat::ZipStore] {
        let name = format!("mixed-{format:?}{}", format.suffix());
        let archive = root.join(&name);
        let progress = Progress::default();
        qingbox::create_archive_with_password(
            &inputs,
            &archive,
            format,
            &progress,
            Some("sample-pass"),
        )
        .unwrap();
        assert_eq!(progress.bytes(), big.len() as u64 + 6);
        assert!(needs_password(
            &process(&archive, Action::Test, &Progress::default()).unwrap_err()
        ));
        let options = ReadOptions {
            password: Some("sample-pass"),
            ..Default::default()
        };
        let out = process_with(
            &archive,
            Action::Extract(root),
            &Progress::default(),
            options,
        )
        .unwrap()
        .output
        .unwrap();
        let reference = format!("external-{format:?}");
        run(
            &seven,
            root,
            &["x", &name, "-psample-pass", &format!("-o{reference}")],
        );
        for dir in [out, root.join(reference)] {
            assert!(dir.join("folder").is_dir());
            for file in inputs.iter().filter(|p| p.is_file()) {
                assert!(
                    fs::read(dir.join(file.file_name().unwrap())).unwrap()
                        == fs::read(file).unwrap()
                );
            }
        }
    }
}

#[test]
#[ignore = "requires Windows tar and 7-Zip"]
fn external_disk_images() {
    let seven = std::env::var("QINGBOX_7Z").unwrap();
    let d = tempdir().unwrap();
    let root = d.path();
    let fixture = b"image interoperability";
    fs::create_dir_all(root.join("folder/empty")).unwrap();
    fs::write(root.join("folder/readme.txt"), fixture).unwrap();
    run(
        "tar.exe",
        root,
        &["--format", "iso9660", "-cf", "disc.iso", "folder"],
    );
    run(&seven, root, &["a", "-twim", "backup.wim", "folder"]);
    for path in ["disc.iso", "backup.wim"] {
        let input = root.join(path);
        let report = process(&input, Action::List, &Progress::default()).unwrap();
        println!("{path} {:?}", report.entries);
        let out = process(&input, Action::Extract(root), &Progress::default())
            .unwrap()
            .output
            .unwrap();
        assert!(out.join("folder/empty").is_dir());
        assert_eq!(fs::read(out.join("folder/readme.txt")).unwrap(), fixture);
    }
}

#[test]
#[ignore = "requires 7-Zip and 128 MiB of temporary storage"]
fn solid_archive_late_selection_and_stream_integrity() {
    use std::collections::HashSet;
    let seven = std::env::var("QINGBOX_7Z").unwrap();
    let d = tempdir().unwrap();
    let folder = d.path().join("solid");
    fs::create_dir(&folder).unwrap();
    for i in 0..64u8 {
        fs::write(folder.join(format!("{i:03}.dat")), vec![i; 2 << 20]).unwrap();
    }
    run(
        &seven,
        d.path(),
        &["a", "-mx=1", "-ms=128m", "-mmt=2", "large.7z", "solid"],
    );
    let path = d.path().join("large.7z");
    let meta = sevenz_rust2::Archive::open(&path).unwrap();
    assert_eq!(
        meta.blocks.len(),
        1,
        "fixture must contain a single solid block"
    );
    let selected = HashSet::from(["solid/063.dat".to_owned()]);
    let progress = Progress::default();
    let out = process_with(
        &path,
        Action::Extract(d.path()),
        &progress,
        ReadOptions {
            selected: Some(&selected),
            ..Default::default()
        },
    )
    .unwrap()
    .output
    .unwrap();
    assert_eq!(
        fs::read(out.join("solid/063.dat")).unwrap(),
        vec![63; 2 << 20]
    );
    assert_eq!(fs::read_dir(out.join("solid")).unwrap().count(), 1);
    assert_eq!(progress.bytes(), 128 << 20);
}

#[test]
#[ignore = "requires local 7-Zip"]
fn encrypted_seven_copy_and_solid_stream_across_volumes() {
    for format in [PackFormat::Seven, PackFormat::SevenFast] {
        check_seven_volumes(format);
    }
}

fn check_seven_volumes(format: PackFormat) {
    let seven = std::env::var("QINGBOX_7Z").unwrap();
    let d = tempdir().unwrap();
    let root = d.path();
    let files = ["random.data", "large1", "empty", "large2"].map(|name| root.join(name));
    let mut x = 0x1357abcd_u32;
    let mut payload = vec![0u8; (1 << 20) + 217];
    for b in &mut payload {
        x ^= x << 13;
        x ^= x >> 17;
        x ^= x << 5;
        *b = x as u8;
    }
    fs::write(&files[0], payload).unwrap();
    fs::write(&files[1], vec![17; (9 << 20) + 19]).unwrap();
    fs::write(&files[2], []).unwrap();
    fs::write(&files[3], vec![32; (9 << 20) + 17]).unwrap();
    let archive = root.join("output.7z");
    let p = Progress::default();
    let first = qingbox::create_with_options(
        &files,
        &archive,
        format,
        &p,
        Some("roundtrip"),
        Some(111111),
    )
    .unwrap();
    assert!(first.with_extension("002").is_file());
    assert!(needs_password(
        &process(&first, Action::List, &Progress::default()).unwrap_err()
    ));
    assert_eq!(p.total_bytes(), Some(p.bytes()));
    run(
        &seven,
        root,
        &["x", "output.7z.001", "-proundtrip", "-oexternal"],
    );
    for original in &files {
        assert!(
            fs::read(root.join("external").join(original.file_name().unwrap())).unwrap()
                == fs::read(original).unwrap()
        );
    }
}
