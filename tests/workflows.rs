use qingbox::{Action, Progress, create_zip, process};
use std::{fs, io::Write, path::Path};
use tempfile::tempdir;
use zip::{CompressionMethod, ZipWriter, write::SimpleFileOptions};

fn zip_sample(file: &Path, paths: &[&str]) {
    let mut z = ZipWriter::new(fs::File::create(file).unwrap());
    for name in paths {
        z.start_file(
            name,
            SimpleFileOptions::default().compression_method(CompressionMethod::Stored),
        )
        .unwrap();
        z.write_all(b"sample-content").unwrap();
    }
    z.finish().unwrap();
}

#[test]
fn recognizes_empty_zip_by_signature_even_when_renamed() {
    let d = tempdir().unwrap();
    let file = d.path().join("empty.data");
    zip_sample(&file, &[]);
    let listing = process(&file, Action::List, &Progress::default()).unwrap();
    assert!(listing.entries.is_empty());
    let output = process(&file, Action::Extract(d.path()), &Progress::default())
        .unwrap()
        .output
        .unwrap();
    assert!(output.is_dir());
    assert_eq!(fs::read_dir(&output).unwrap().count(), 0);
}

#[test]
fn unicode_zip_roundtrip_preserves_empty_dirs_and_avoids_double_root() {
    let d = tempdir().unwrap();
    let src = d.path().join("资料");
    fs::create_dir_all(src.join("空目录")).unwrap();
    fs::write(src.join("测试.txt"), "明天见").unwrap();
    fs::write(src.join("空文件"), []).unwrap();
    let zip = d.path().join("资料.zip");
    create_zip(std::slice::from_ref(&src), &zip, &Progress::default()).unwrap();
    let list = process(&zip, Action::List, &Progress::default()).unwrap();
    assert_eq!(list.entries.len(), 4);
    assert_eq!(list.format, "ZIP");
    let test = process(&zip, Action::Test, &Progress::default()).unwrap();
    assert!(test.output.is_none());
    assert_eq!(fs::read_dir(d.path()).unwrap().count(), 2);
    let root = process(&zip, Action::Extract(d.path()), &Progress::default())
        .unwrap()
        .output
        .unwrap();
    assert_eq!(root, d.path().join("资料 (2)"));
    assert!(root.join("空目录").is_dir());
    assert_eq!(fs::read_to_string(root.join("测试.txt")).unwrap(), "明天见");
    assert_eq!(fs::metadata(root.join("空文件")).unwrap().len(), 0);
    assert!(src.join("测试.txt").exists());
}

#[test]
fn zip_create_refuses_overwrite_recursion_and_duplicate_sources() {
    let d = tempdir().unwrap();
    let zip = d.path().join("existing.zip");
    let source = d.path().join("src");
    fs::create_dir(&source).unwrap();
    fs::write(&zip, b"original").unwrap();
    for path in [&zip, &source.join("recursive.zip")] {
        assert!(create_zip(std::slice::from_ref(&source), path, &Progress::default()).is_err());
    }
    assert!(
        create_zip(
            &[source.clone(), source],
            &d.path().join("duplicate.zip"),
            &Progress::default()
        )
        .is_err()
    );
    assert_eq!(fs::read(&zip).unwrap(), b"original");
    assert_eq!(fs::read_dir(d.path()).unwrap().count(), 2);
}

#[test]
fn unsafe_or_colliding_entry_rolls_back_previous_files() {
    for invalid in [
        "../escape.txt",
        r"a\..\outside.txt",
        "folder/A.TXT",
        "NUL.txt",
        "file:ads",
    ] {
        let d = tempdir().unwrap();
        let zip = d.path().join("unsafe.zip");
        zip_sample(&zip, &["folder/a.txt", invalid]);
        assert!(
            process(&zip, Action::Extract(d.path()), &Progress::default()).is_err(),
            "{invalid}"
        );
        assert_eq!(fs::read_dir(d.path()).unwrap().count(), 1);
    }
}

#[test]
fn corrupt_zip_does_not_publish_partial_output() {
    let d = tempdir().unwrap();
    let zip = d.path().join("bad.zip");
    zip_sample(&zip, &["first", "second"]);
    let mut bytes = fs::read(&zip).unwrap();
    let i = bytes
        .windows(14)
        .rposition(|w| w == b"sample-content")
        .unwrap();
    bytes[i] ^= 1;
    fs::write(&zip, &bytes).unwrap();
    assert!(process(&zip, Action::Test, &Progress::default()).is_err());
    assert!(process(&zip, Action::Extract(d.path()), &Progress::default()).is_err());
    assert_eq!(fs::read_dir(d.path()).unwrap().count(), 1);
}

#[test]
fn cancellation_and_unknown_inputs_preserve_files() {
    let d = tempdir().unwrap();
    let file = d.path().join("fake.zip");
    fs::write(&file, b"not an archive").unwrap();
    assert!(process(&file, Action::List, &Progress::default()).is_err());
    let p = Progress::default();
    p.cancel();
    assert!(create_zip(std::slice::from_ref(&file), &d.path().join("out.zip"), &p).is_err());
    assert!(process(&file, Action::Extract(d.path()), &p).is_err());
    assert_eq!(fs::read_dir(d.path()).unwrap().count(), 1);
}

#[test]
fn rejects_tar_links_and_truncated_gzip_trailer() {
    use flate2::{Compression, write::GzEncoder};
    let d = tempdir().unwrap();
    let path = d.path().join("sample.tar");
    let mut t = tar::Builder::new(fs::File::create(&path).unwrap());
    let mut h = tar::Header::new_gnu();
    h.set_entry_type(tar::EntryType::Symlink);
    h.set_size(0);
    t.append_link(&mut h, "link", "outside").unwrap();
    t.finish().unwrap();
    assert!(process(&path, Action::Extract(d.path()), &Progress::default()).is_err());
    let mut gz = GzEncoder::new(Vec::new(), Compression::fast());
    gz.write_all(b"hello").unwrap();
    let mut bytes = gz.finish().unwrap();
    bytes.pop();
    let stream = d.path().join("bad.gz");
    fs::write(&stream, bytes).unwrap();
    assert!(process(&stream, Action::Extract(d.path()), &Progress::default()).is_err());
    assert_eq!(fs::read_dir(d.path()).unwrap().count(), 2);
}
