use qingbox::{
    Action, PackFormat, Progress, ReadOptions, create_with_options, process, process_with,
};
use std::{collections::HashSet, fs, io::Write};
use tempfile::tempdir;

fn record(out: &mut Vec<u8>, name: &str, mode: u32, data: &[u8], crc: bool) {
    let sum = if crc {
        data.iter().map(|&c| c as u32).sum::<u32>()
    } else {
        0
    };
    let magic = if crc { "070702" } else { "070701" };
    out.extend(magic.as_bytes());
    for field in [
        1,
        mode,
        0,
        0,
        1,
        0,
        data.len() as u32,
        0,
        0,
        0,
        0,
        name.len() as u32 + 1,
        sum,
    ] {
        write!(out, "{field:08x}").unwrap();
    }
    out.extend(name.as_bytes());
    out.push(0);
    out.resize(out.len().next_multiple_of(4), 0);
    out.extend(data);
    out.resize(out.len().next_multiple_of(4), 0);
}

fn cpio(name: &str, mode: u32) -> Vec<u8> {
    let mut body = Vec::new();
    record(&mut body, "./etc", 0o040755, b"", false);
    record(&mut body, name, mode, b"hello, tests", true);
    record(&mut body, "TRAILER!!!", 0, b"", false);
    body
}

fn rpm(payload: &[u8]) -> Vec<u8> {
    let mut raw = vec![0; 96];
    raw[..6].copy_from_slice(&[0xed, 0xab, 0xee, 0xdb, 3, 0]);
    raw[78..80].copy_from_slice(&5u16.to_be_bytes());
    for _ in 0..2 {
        raw.extend([0x8e, 0xad, 0xe8, 1]);
        raw.extend([0; 12]);
    }
    let mut encoder = flate2::write::GzEncoder::new(raw, flate2::Compression::fast());
    encoder.write_all(payload).unwrap();
    encoder.finish().unwrap()
}

fn lha(name: &str, data: &[u8]) -> Vec<u8> {
    let mut raw = vec![0; 2];
    raw.extend(b"-lh0-");
    raw.extend((data.len() as u32).to_le_bytes());
    raw.extend((data.len() as u32).to_le_bytes());
    raw.extend([0, 0, 0, 0, 0x20, 0, name.len() as u8]);
    raw.extend(name.as_bytes());
    let mut crc = 0u16;
    for &b in data {
        crc ^= b as u16;
        for _ in 0..8 {
            crc = if crc & 1 != 0 {
                (crc >> 1) ^ 0xa001
            } else {
                crc >> 1
            };
        }
    }
    raw.extend(crc.to_le_bytes());
    raw[0] = (raw.len() - 2) as u8;
    raw[1] = raw[2..].iter().fold(0u8, |x, y| x.wrapping_add(*y));
    raw.extend(data);
    raw.push(0);
    raw
}

fn deb() -> Vec<u8> {
    let mut out = b"!<arch>\n".to_vec();
    for (name, data) in [
        ("debian-binary", b"2.0\n".as_slice()),
        ("control.tar.gz", b"odd"),
        ("data.tar.xz", b"payload"),
    ] {
        writeln!(
            out,
            "{name:<16}{:<12}{:<6}{:<6}{:<8}{:<10}\x60",
            0,
            0,
            0,
            100644,
            data.len()
        )
        .unwrap();
        out.extend(data);
        if data.len() % 2 != 0 {
            out.push(b'\n');
        }
    }
    out
}

#[test]
fn packages_are_read_as_data_never_installed() {
    let d = tempdir().unwrap();
    let contents = cpio("./etc/notes.txt", 0o100644);
    for (suffix, data, member, want) in [
        ("rpm", rpm(&contents), "etc/notes.txt", "hello, tests"),
        ("cpio", contents, "etc/notes.txt", "hello, tests"),
        ("deb", deb(), "data.tar.xz", "payload"),
        ("lzh", lha("notes.txt", b"hello"), "notes.txt", "hello"),
    ] {
        let path = d.path().join(format!("sample.{suffix}"));
        fs::write(&path, data).unwrap();
        let listing = process(&path, Action::List, &Progress::default()).unwrap();
        assert_eq!(listing.format, suffix.to_uppercase());
        let selected = HashSet::from([member.to_string()]);
        let preview = process_with(
            &path,
            Action::Preview,
            &Progress::default(),
            ReadOptions {
                selected: Some(&selected),
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(preview.preview.unwrap(), want.as_bytes());
        let out = process(&path, Action::Extract(d.path()), &Progress::default())
            .unwrap()
            .output
            .unwrap();
        assert_eq!(fs::read(out.join(member)).unwrap(), want.as_bytes());
    }
}

#[test]
fn invalid_paths_checksums_links_and_truncation_never_publish() {
    let d = tempdir().unwrap();
    let mut checksum = cpio("etc/x", 0o100644);
    let i = checksum.windows(5).position(|s| s == b"hello").unwrap();
    checksum[i] ^= 1;
    let mut bad_lha = lha("test", b"abcdef");
    let i = bad_lha.len() - 2;
    bad_lha[i] ^= 1;
    let mut short = deb();
    short.truncate(short.len() - 4);
    let mut bad_rpm = rpm(&cpio("readme", 0o100644));
    bad_rpm[104..108].fill(255);
    let path = d.path().join("bad.bin");
    for data in [
        checksum,
        bad_lha,
        short,
        bad_rpm,
        cpio("../../bad", 0o100644),
        cpio("link", 0o120777),
        lha("..\\bad", b"x"),
        rpm(&cpio("/absolute", 0o100644)),
    ] {
        fs::write(&path, data).unwrap();
        assert!(process(&path, Action::Extract(d.path()), &Progress::default()).is_err());
        assert_eq!(fs::read_dir(d.path()).unwrap().count(), 1);
    }
}

#[test]
fn split_seek_back_limits_and_stale_parts() {
    let d = tempdir().unwrap();
    let source = d.path().join("data");
    let out = d.path().join("file.zip");
    let payload = vec![33; 51200];
    fs::write(&source, &payload).unwrap();
    let attempt = |size| {
        create_with_options(
            std::slice::from_ref(&source),
            &out,
            PackFormat::ZipStore,
            &Progress::default(),
            None,
            Some(size),
        )
    };
    assert!(attempt(0).is_err());
    assert!(attempt(64).is_err());
    assert_eq!(fs::read_dir(d.path()).unwrap().count(), 1);
    let stale = d.path().join("file.zip.499");
    fs::write(&stale, b"keep").unwrap();
    assert!(attempt(1024).is_err());
    assert_eq!(fs::read(&stale).unwrap(), b"keep");
    fs::remove_file(stale).unwrap();
    let first = attempt(1024).unwrap();
    assert_eq!(fs::metadata(&first).unwrap().len(), 1024);
    let dir = process(&first, Action::Extract(d.path()), &Progress::default())
        .unwrap()
        .output
        .unwrap();
    assert_eq!(fs::read(dir.join("data")).unwrap(), payload);
    assert!(!out.exists());
}

#[test]
fn preview_limit_rejects_large_and_multiple_members_without_saving() {
    let d = tempdir().unwrap();
    let path = d.path().join("large.zip");
    let mut z = zip::ZipWriter::new(fs::File::create(&path).unwrap());
    z.start_file("large", zip::write::SimpleFileOptions::default())
        .unwrap();
    z.write_all(&vec![42; qingbox::PREVIEW_LIMIT as usize + 1])
        .unwrap();
    z.finish().unwrap();
    for names in [vec!["large"], vec!["large", "two"], vec![]] {
        let selected = names.into_iter().map(str::to_owned).collect();
        assert!(
            process_with(
                &path,
                Action::Preview,
                &Progress::default(),
                ReadOptions {
                    selected: Some(&selected),
                    ..Default::default()
                }
            )
            .is_err()
        );
    }
    assert_eq!(fs::read_dir(d.path()).unwrap().count(), 1);
}

#[test]
#[ignore = "requires Windows tar and 7-Zip"]
fn independent_readers_and_writers() {
    use std::process::Command;
    let d = tempdir().unwrap();
    let cwd = d.path();
    let seven = std::env::var("QINGBOX_7Z").unwrap();
    let run = |tool: &str, args: &[&str]| {
        let result = Command::new(tool)
            .args(args)
            .current_dir(cwd)
            .output()
            .unwrap();
        assert!(
            result.status.success(),
            "{args:?}: {}",
            String::from_utf8_lossy(&result.stderr)
        );
    };
    fs::write(cwd.join("note.txt"), b"platform").unwrap();
    fs::write(cwd.join("debian-binary"), b"2.0\n").unwrap();
    run(
        "tar.exe",
        &["--format", "newc", "-cf", "new.cpio", "note.txt"],
    );
    for f in ["control.tar.gz", "data.tar.gz"] {
        run("tar.exe", &["-czf", f, "note.txt"]);
    }
    run(
        "tar.exe",
        &[
            "--format",
            "arsvr4",
            "-cf",
            "sample.deb",
            "debian-binary",
            "control.tar.gz",
            "data.tar.gz",
        ],
    );
    fs::write(cwd.join("store.lzh"), lha("data.txt", b"platform")).unwrap();
    run(&seven, &["t", "store.lzh"]);
    let payload = fs::read(cwd.join("new.cpio")).unwrap();
    fs::write(cwd.join("software.rpm"), rpm(&payload)).unwrap();
    for f in ["new.cpio", "sample.deb", "store.lzh", "software.rpm"] {
        let report = process(&cwd.join(f), Action::Extract(cwd), &Progress::default()).unwrap();
        let root = report.output.unwrap();
        let file = match f {
            "sample.deb" => "data.tar.gz",
            "store.lzh" => "data.txt",
            _ => "note.txt",
        };
        if f == "sample.deb" {
            assert_eq!(
                fs::read(root.join(file)).unwrap(),
                fs::read(cwd.join(file)).unwrap()
            );
        } else {
            assert_eq!(fs::read(root.join(file)).unwrap(), b"platform");
        }
    }
}
