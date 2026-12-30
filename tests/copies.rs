use qingbox::{Action, Progress, ZipPlan, copy_zip, process};
use std::{fs, io::Write, path::Path};
use zip::{ZipWriter, write::SimpleFileOptions};

fn source(d: &Path) -> std::path::PathBuf {
    let path = d.join("source.zip");
    let mut zip = ZipWriter::new(fs::File::create(&path).unwrap());
    let options = SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored);
    zip.add_directory("资料/", options).unwrap();
    for name in ["资料/note.txt", "omit.bin"] {
        zip.start_file(name, options).unwrap();
        zip.write_all(b"unchanged payload").unwrap();
    }
    zip.finish().unwrap();
    path
}

#[test]
fn zip_edits_are_new_copies_and_protect_the_original() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    let path = source(d);
    let before = fs::read(&path).unwrap();
    let target = d.join("copy.zip");
    let new = d.join("item.txt");
    fs::write(&new, b"new").unwrap();
    let plan = ZipPlan {
        rename: vec![("资料".into(), "整理".into())],
        remove: vec!["omit.bin".into()],
        add: vec![new],
        ..Default::default()
    };
    let count = copy_zip(&path, &target, &plan, &Progress::default()).unwrap();
    assert_eq!(count, 3);
    let out = process(&target, Action::Extract(d), &Progress::default())
        .unwrap()
        .output
        .unwrap();
    assert_eq!(
        fs::read(out.join("整理/note.txt")).unwrap(),
        b"unchanged payload"
    );
    assert_eq!(fs::read(out.join("item.txt")).unwrap(), b"new");
    assert!(!out.join("omit.bin").exists());
    assert!(copy_zip(&path, &path, &plan, &Progress::default()).is_err());
    assert!(copy_zip(&path, &target, &plan, &Progress::default()).is_err());
    assert_eq!(fs::read(path).unwrap(), before);
}

#[test]
fn rebuild_checks_each_intact_local_record_and_rejects_crc_damage() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    let path = source(d);
    let mut local = fs::read(&path).unwrap();
    let at = local.windows(4).position(|w| w == b"PK\x01\x02").unwrap();
    local.truncate(at);
    fs::write(&path, &local).unwrap();
    assert!(process(&path, Action::List, &Progress::default()).is_err());
    let plan = ZipPlan {
        rebuild: true,
        ..Default::default()
    };
    let target = d.join("fixed.zip");
    assert_eq!(
        copy_zip(&path, &target, &plan, &Progress::default()).unwrap(),
        3
    );
    assert_eq!(fs::read(&path).unwrap(), local);
    assert_eq!(
        process(&target, Action::Test, &Progress::default())
            .unwrap()
            .entries
            .len(),
        3
    );
    let i = local.windows(9).position(|s| s == b"unchanged").unwrap();
    local[i] ^= 1;
    fs::write(&path, &local).unwrap();
    let bad = d.join("bad.zip");
    assert!(copy_zip(&path, &bad, &plan, &Progress::default()).is_err());
    assert!(!bad.exists());
    local[i] ^= 1;
    local.truncate(local.len() - 3);
    fs::write(&path, &local).unwrap();
    assert!(copy_zip(&path, &bad, &plan, &Progress::default()).is_err());
    assert!(!bad.exists());
}

#[test]
fn conflicts_unsafe_paths_and_encryption_stop_a_rewrite() {
    let dir = tempfile::tempdir().unwrap();
    let path = source(dir.path());
    let out = dir.path().join("blocked.zip");
    for dest in ["../oops", "omit.bin", "NUL"] {
        let plan = ZipPlan {
            rename: vec![("资料/note.txt".into(), dest.into())],
            ..Default::default()
        };
        assert!(copy_zip(&path, &out, &plan, &Progress::default()).is_err());
        assert!(!out.exists());
    }
    let protected = dir.path().join("encrypted.zip");
    qingbox::create_archive_with_password(
        &[path],
        &protected,
        qingbox::PackFormat::Zip,
        &Progress::default(),
        Some("example"),
    )
    .unwrap();
    for rebuild in [false, true] {
        let plan = ZipPlan {
            rebuild,
            ..Default::default()
        };
        assert!(copy_zip(&protected, &out, &plan, &Progress::default()).is_err());
        assert!(!out.exists());
    }
}
