use qingbox::{Action, Progress, ReadOptions, needs_password, process, process_with};
use std::{collections::HashSet, fs, io::Write};
use zip::{ZipWriter, write::SimpleFileOptions};

#[test]
fn mixed_encryption_requests_only_selected_secrets_and_rolls_back() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("mixed.zip");
    let mut zip = ZipWriter::new(fs::File::create(&path).unwrap());
    for (name, secret) in [("readme", None), ("a", Some("alpha")), ("b", Some("bravo"))] {
        let mut opts = SimpleFileOptions::default();
        if let Some(pass) = secret {
            opts = opts.with_aes_encryption(zip::AesMode::Aes256, pass);
        }
        zip.start_file(name, opts).unwrap();
        zip.write_all(name.as_bytes()).unwrap();
    }
    zip.finish().unwrap();
    for (name, secret) in [("readme", None), ("a", Some("alpha")), ("b", Some("bravo"))] {
        let names = HashSet::from([name.to_owned()]);
        let result = process_with(
            &path,
            Action::Preview,
            &Progress::default(),
            ReadOptions {
                password: secret,
                selected: Some(&names),
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(result.preview.unwrap(), name.as_bytes());
    }
    let err = process_with(
        &path,
        Action::Extract(dir.path()),
        &Progress::default(),
        ReadOptions {
            password: Some("alpha"),
            ..Default::default()
        },
    )
    .unwrap_err();
    assert!(needs_password(&err));
    assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);
}

#[test]
fn many_writers_are_joined_even_when_the_last_member_is_invalid() {
    let d = tempfile::tempdir().unwrap();
    let path = d.path().join("many.zip");
    let mut zip = ZipWriter::new(fs::File::create(&path).unwrap());
    for i in 0..300 {
        let name = if i == 299 {
            "../invalid".into()
        } else {
            format!("inner/{i}.bin")
        };
        zip.start_file(name, SimpleFileOptions::default()).unwrap();
        zip.write_all(&[7; 4096]).unwrap();
    }
    zip.finish().unwrap();
    assert!(process(&path, Action::Extract(d.path()), &Progress::default()).is_err());
    assert_eq!(fs::read_dir(d.path()).unwrap().count(), 1);
}

#[test]
fn small_zip_queue_preserves_download_zones_and_empty_files() {
    let d = tempfile::tempdir().unwrap();
    let path = d.path().join("many.zip");
    let mut zip = ZipWriter::new(fs::File::create(&path).unwrap());
    for i in 0..300 {
        zip.start_file(format!("dir/{i}"), SimpleFileOptions::default())
            .unwrap();
        if i > 0 {
            zip.write_all(i.to_string().as_bytes()).unwrap();
        }
    }
    zip.finish().unwrap();
    #[cfg(windows)]
    fs::write(
        d.path().join("many.zip:Zone.Identifier"),
        b"[ZoneTransfer]\r\nZoneId=3\r\n",
    )
    .unwrap();
    let root = process(&path, Action::Extract(d.path()), &Progress::default())
        .unwrap()
        .output
        .unwrap();
    assert!(fs::read(root.join("dir/0")).unwrap().is_empty());
    for i in 1..300 {
        assert_eq!(
            fs::read_to_string(root.join(format!("dir/{i}"))).unwrap(),
            i.to_string()
        );
        #[cfg(windows)]
        assert!(
            fs::read_to_string(root.join(format!("dir/{i}:Zone.Identifier")))
                .unwrap()
                .contains("ZoneId=3")
        );
    }
}
