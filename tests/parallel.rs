use qingbox::{
    Action, PackFormat, Progress, ReadOptions, create_archive, create_with_options, process,
    process_with,
};
use std::{collections::HashSet, fs, io::Read};

#[test]
fn catalog_reads_current_size_after_write_through_another_hard_link() {
    for (name, format) in [
        ("a.7z", PackFormat::Seven),
        ("fast.7z", PackFormat::SevenFast),
        ("b.zip", PackFormat::Zip),
    ] {
        // Opening the alias can refresh its stale directory entry on NTFS.
        let d = tempfile::tempdir().unwrap();
        let root = d.path();
        let input = root.join("input");
        fs::create_dir(&input).unwrap();
        let build = root.join("build");
        fs::write(&build, vec![0; 1 << 20]).unwrap();
        fs::hard_link(&build, input.join("artifact")).unwrap();
        fs::write(&build, b"rebuilt").unwrap();
        let archive = root.join(name);
        let p = Progress::default();
        create_archive(std::slice::from_ref(&input), &archive, format, &p).unwrap();
        assert_eq!(p.total_bytes(), Some(7));
        assert_eq!(p.bytes(), 7);
        let out = process(&archive, Action::Extract(root), &Progress::default())
            .unwrap()
            .output
            .unwrap();
        assert_eq!(fs::read(out.join("input/artifact")).unwrap(), b"rebuilt");
    }
}

fn mixed(size: usize) -> Vec<u8> {
    let mut seed = 17u32;
    (0..size)
        .map(|i| {
            seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
            if i % 113 < 60 {
                (seed >> 24) as u8
            } else {
                i as u8
            }
        })
        .collect()
}

#[test]
fn zip_pieces_keep_entry_order_lengths_crc_and_split_offsets() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let contents = mixed((2 << 20) + 57);
    let inputs = ["开头", "empty", "exact", "tail"].map(|name| root.join(name));
    for (p, len) in inputs.iter().zip([contents.len(), 0, 1 << 20, 37]) {
        fs::write(p, &contents[..len]).unwrap();
    }
    for (n, format) in [
        PackFormat::Zip,
        PackFormat::ZipStandard,
        PackFormat::ZipStore,
    ]
    .into_iter()
    .enumerate()
    {
        let progress = Progress::default();
        let first = create_with_options(
            &inputs,
            &root.join(format!("{n}.zip")),
            format,
            &progress,
            None,
            Some(65521),
        )
        .unwrap();
        let read = Progress::default();
        let result = process(&first, Action::Extract(root), &read).unwrap();
        assert_eq!(read.bytes(), progress.bytes());
        assert_eq!(read.total_bytes(), Some(read.bytes()));
        assert_eq!(progress.entries(), 4);
        let out = result.output.unwrap();
        for (input, entry) in inputs.iter().zip(&result.entries) {
            assert_eq!(input.file_name().unwrap(), entry.name.as_str());
            assert_eq!(
                fs::read(input).unwrap(),
                fs::read(out.join(&entry.name)).unwrap()
            );
        }
    }
}

#[test]
fn incompressible_pieces_roundtrip_on_both_sides_of_chunk_boundaries() {
    use std::num::Wrapping;
    let temp = tempfile::tempdir().unwrap();
    let mut seed = Wrapping(0x7313_057bu32);
    let block = 1 << 20;
    let data: Vec<_> = (0..2 * block + 1)
        .map(|_| {
            seed ^= seed << 13;
            seed ^= seed >> 17;
            seed ^= seed << 5;
            seed.0 as u8
        })
        .collect();
    let sizes = [block - 1, block, block + 1, 2 * block, data.len()];
    let files = sizes.map(|n| {
        let path = temp.path().join(n.to_string());
        fs::write(&path, &data[..n]).unwrap();
        path
    });
    for format in [PackFormat::Zip, PackFormat::ZipStandard] {
        let archive = temp.path().join(format!("{format:?}.zip"));
        create_archive(&files, &archive, format, &Progress::default()).unwrap();
        let mut zip = zip::ZipArchive::new(fs::File::open(&archive).unwrap()).unwrap();
        for (i, n) in sizes.iter().copied().enumerate() {
            let mut file = zip.by_index(i).unwrap();
            assert_eq!(file.name().unwrap(), n.to_string());
            assert_eq!(file.crc32(), crc32fast::hash(&data[..n]));
            let mut bytes = Vec::new();
            file.read_to_end(&mut bytes).unwrap();
            assert!(bytes == data[..n]);
        }
        // Rebuilding uses only local records, independent of the central index.
        let rebuilt = archive.with_extension("rebuilt.zip");
        qingbox::copy_zip(
            &archive,
            &rebuilt,
            &qingbox::ZipPlan {
                rebuild: true,
                ..Default::default()
            },
            &Progress::default(),
        )
        .unwrap();
        process(&rebuilt, Action::Test, &Progress::default()).unwrap();
    }
}

#[test]
fn single_deflate_pipeline_validates_data_and_rolls_back_crc_errors() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("payload");
    let archive = temp.path().join("one.zip");
    let data = mixed((8 << 20) + 31);
    fs::write(&path, &data).unwrap();
    create_archive(&[path], &archive, PackFormat::Zip, &Progress::default()).unwrap();
    let result = process(&archive, Action::Extract(temp.path()), &Progress::default()).unwrap();
    assert_eq!(
        fs::read(result.output.unwrap().join("payload")).unwrap(),
        data
    );
    let mut contents = fs::read(&archive).unwrap();
    let cd = contents
        .windows(4)
        .rposition(|w| w == b"PK\x01\x02")
        .unwrap();
    for delta in [-1i32, 1] {
        let mut bad = contents.clone();
        let packed = u32::from_le_bytes(bad[cd + 20..cd + 24].try_into().unwrap());
        bad[cd + 20..cd + 24]
            .copy_from_slice(&packed.checked_add_signed(delta).unwrap().to_le_bytes());
        fs::write(&archive, bad).unwrap();
        assert!(process(&archive, Action::Test, &Progress::default()).is_err());
    }
    contents[cd + 16] ^= 1;
    fs::write(&archive, contents).unwrap();
    let count = fs::read_dir(temp.path()).unwrap().count();
    assert!(process(&archive, Action::Extract(temp.path()), &Progress::default()).is_err());
    assert_eq!(fs::read_dir(temp.path()).unwrap().count(), count);
}

#[test]
fn parallel_failure_does_not_publish_other_decoded_members() {
    let temp = tempfile::tempdir().unwrap();
    let archive = temp.path().join("parallel.zip");
    let inputs = (0..40)
        .map(|i| {
            let source = temp.path().join(i.to_string());
            fs::write(&source, vec![i as u8; 32768]).unwrap();
            source
        })
        .collect::<Vec<_>>();
    create_archive(&inputs, &archive, PackFormat::Zip, &Progress::default()).unwrap();
    let mut data = fs::read(&archive).unwrap();
    let cd = data.windows(4).rposition(|w| w == b"PK\x01\x02").unwrap();
    data[cd + 16] ^= 1;
    fs::write(&archive, data).unwrap();
    assert!(process(&archive, Action::Extract(temp.path()), &Progress::default()).is_err());
    assert_eq!(fs::read_dir(temp.path()).unwrap().count(), inputs.len() + 1);
}

#[test]
fn solid_blocks_are_independent_and_keep_interspersed_empty_entries() {
    let temp = tempfile::tempdir().unwrap();
    let inputs = (0..80)
        .map(|i| {
            let source = temp.path().join(format!("{i:02}.txt"));
            if i == 1 {
                fs::create_dir(&source).unwrap();
            } else {
                fs::write(&source, vec![i as u8; if i == 2 { 0 } else { 128 << 10 }]).unwrap();
            }
            source
        })
        .collect::<Vec<_>>();
    let archive = temp.path().join("solid.7z");
    create_archive(&inputs, &archive, PackFormat::Seven, &Progress::default()).unwrap();
    let meta = sevenz_rust2::Archive::open(&archive).unwrap();
    assert!(meta.is_solid);
    assert!(meta.blocks.len() > 1);
    let last = *meta.stream_map.file_block_index.last().unwrap();
    let required: u64 = meta
        .files
        .iter()
        .zip(&meta.stream_map.file_block_index)
        .filter(|(_, block)| **block == last)
        .map(|(f, _)| f.size)
        .sum();
    let all = process(&archive, Action::Extract(temp.path()), &Progress::default()).unwrap();
    let output = all.output.unwrap();
    assert!(output.join("01.txt").is_dir());
    assert!(fs::read(output.join("02.txt")).unwrap().is_empty());
    // Streamless entries within the first solid block need no dictionary.
    assert!(meta.stream_map.file_block_index[2].is_some());
    let empty = HashSet::from(["01.txt".to_owned(), "02.txt".to_owned()]);
    let progress = Progress::default();
    let selected_empty = process_with(
        &archive,
        Action::Extract(temp.path()),
        &progress,
        ReadOptions {
            selected: Some(&empty),
            ..Default::default()
        },
    )
    .unwrap()
    .output
    .unwrap();
    assert_eq!(progress.bytes(), 0);
    assert_eq!(fs::read_dir(&selected_empty).unwrap().count(), 2);
    assert!(selected_empty.join("01.txt").is_dir());
    assert!(fs::read(selected_empty.join("02.txt")).unwrap().is_empty());
    let progress = Progress::default();
    let selected = HashSet::from(["79.txt".to_string()]);
    let report = process_with(
        &archive,
        Action::Extract(temp.path()),
        &progress,
        ReadOptions {
            selected: Some(&selected),
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(progress.bytes(), required);
    assert_eq!(progress.total_bytes(), Some(required));
    let dest = report.output.unwrap();
    assert_eq!(fs::read_dir(&dest).unwrap().count(), 1);
    assert_eq!(fs::read(dest.join("79.txt")).unwrap(), vec![79; 128 << 10]);
}

#[test]
fn aes_batch_assembly_retains_each_password_and_payload() {
    let temp = tempfile::tempdir().unwrap();
    let archive = temp.path().join("protected.zip");
    let files = (0..12)
        .map(|i| {
            let file = temp.path().join(format!("{i}.bin"));
            fs::write(&file, vec![i as u8; i * 71]).unwrap();
            file
        })
        .collect::<Vec<_>>();
    create_with_options(
        &files,
        &archive,
        PackFormat::Zip,
        &Progress::default(),
        Some("秘密"),
        None,
    )
    .unwrap();
    let mut zip = zip::ZipArchive::new(fs::File::open(archive).unwrap()).unwrap();
    for (i, file) in files.iter().enumerate() {
        let mut member = zip.by_index_decrypt(i, "秘密".as_bytes()).unwrap();
        assert!(member.encrypted());
        assert_eq!(member.name().unwrap(), format!("{i}.bin"));
        let mut data = Vec::new();
        member.read_to_end(&mut data).unwrap();
        assert_eq!(data, fs::read(file).unwrap());
    }
}

fn noise(len: usize) -> Vec<u8> {
    let mut x = 0x243f6a88u32;
    (0..len)
        .map(|_| {
            x ^= x << 13;
            x ^= x >> 17;
            x ^= x << 5;
            x as u8
        })
        .collect()
}

#[test]
fn zip_stores_expanding_single_pieces_but_keeps_multichunk_streams_intact() {
    let d = tempfile::tempdir().unwrap();
    let root = d.path();
    let files = ["tiny", "random", "text", "large"].map(|s| root.join(s));
    fs::write(&files[0], b"x").unwrap();
    fs::write(&files[1], noise(1 << 20)).unwrap();
    fs::write(&files[2], vec![7; 8192]).unwrap();
    fs::write(&files[3], noise((1 << 20) + 1)).unwrap();
    for (name, format) in [
        ("quick.zip", PackFormat::Zip),
        ("std.zip", PackFormat::ZipStandard),
    ] {
        let archive = root.join(name);
        create_archive(&files, &archive, format, &Progress::default()).unwrap();
        let mut zip = zip::ZipArchive::new(fs::File::open(&archive).unwrap()).unwrap();
        for (i, path) in files.iter().enumerate() {
            let mut item = zip.by_index(i).unwrap();
            let method = if i < 2 {
                zip::CompressionMethod::Stored
            } else {
                zip::CompressionMethod::Deflated
            };
            assert_eq!(item.compression(), method);
            let mut actual = Vec::new();
            item.read_to_end(&mut actual).unwrap();
            assert!(actual == fs::read(path).unwrap());
        }
    }
}

#[test]
fn seven_groups_a_large_tree_but_keeps_explicit_input_order() {
    let d = tempfile::tempdir().unwrap();
    let root = d.path();
    let tree = root.join("tree");
    let mut files = Vec::new();
    for sub in ["a", "b"] {
        let folder = tree.join(sub);
        fs::create_dir_all(&folder).unwrap();
        for i in 0..66 {
            let ext = if i % 2 == 0 { "txt" } else { "rs" };
            let path = folder.join(format!("{sub}{i:02}.{ext}"));
            fs::write(&path, format!("{sub}{i:02}")).unwrap();
            files.push(path);
        }
    }
    let pack = |name: &str, inputs: &[std::path::PathBuf]| {
        let path = root.join(name);
        create_archive(inputs, &path, PackFormat::Seven, &Progress::default()).unwrap();
        let meta = sevenz_rust2::Archive::open(&path).unwrap();
        (path, meta.files)
    };
    let (path, entries) = pack("bundle.7z", &[tree]);
    assert_eq!(entries.len(), files.len() + 3);
    assert!(entries[..3].iter().all(|f| f.is_directory));
    assert!(entries[3..69].iter().all(|f| f.name.ends_with(".rs")));
    assert!(entries[69..].iter().all(|f| f.name.ends_with(".txt")));
    let out = process(&path, Action::Extract(root), &Progress::default())
        .unwrap()
        .output
        .unwrap();
    for file in &files {
        let relative = file.strip_prefix(root).unwrap();
        assert_eq!(
            fs::read(out.join(relative)).unwrap(),
            fs::read(file).unwrap()
        );
    }
    let (_, entries) = pack("selection.7z", &files);
    assert_eq!(entries.len(), files.len());
    for (entry, file) in entries.iter().zip(&files) {
        assert_eq!(entry.name, file.file_name().unwrap().to_str().unwrap());
    }
}

#[test]
fn seven_method_choice_checks_content_and_preserves_order_and_sizes() {
    use sevenz_rust2::EncoderMethod;
    let d = tempfile::tempdir().unwrap();
    let root = d.path();
    let paths = [
        "noise.txt",
        "empty",
        "mixed.zip",
        "same.zip",
        "tail",
        "periodic.bin",
    ]
    .map(|s| root.join(s));
    let data = noise(1024 * 1024 + 53);
    fs::write(&paths[0], &data).unwrap();
    fs::write(&paths[1], []).unwrap();
    let mut alternating = data[..512 * 1024].to_vec();
    alternating.resize(1024 * 1024, 0);
    fs::write(&paths[2], alternating.repeat(2)).unwrap();
    fs::write(&paths[3], vec![7; 1024 * 1024]).unwrap();
    fs::write(&paths[4], b"last").unwrap();
    fs::write(&paths[5], data[..256 * 1024].repeat(8)).unwrap();
    let path = root.join("mixed.7z");
    let p = Progress::default();
    create_archive(&paths, &path, PackFormat::Seven, &p).unwrap();
    let meta = sevenz_rust2::Archive::open(&path).unwrap();
    assert_eq!(meta.files.len(), paths.len());
    let method = |i: usize| {
        meta.blocks[meta.stream_map.file_block_index[i].unwrap()].coders[0].encoder_method_id()
    };
    assert_eq!(method(0), EncoderMethod::ID_COPY);
    assert_eq!(method(2), EncoderMethod::ID_LZMA2);
    assert_eq!(method(3), EncoderMethod::ID_LZMA2);
    assert_eq!(method(5), EncoderMethod::ID_LZMA2);
    assert_eq!(
        p.bytes(),
        paths
            .iter()
            .map(|f| f.metadata().unwrap().len())
            .sum::<u64>()
    );
    assert_eq!(p.total_bytes(), Some(p.bytes()));
    let out = process(&path, Action::Extract(root), &Progress::default())
        .unwrap()
        .output
        .unwrap();
    for (file, original) in meta.files.iter().zip(&paths) {
        assert_eq!(file.name, original.file_name().unwrap().to_str().unwrap());
        assert!(fs::read(out.join(&file.name)).unwrap() == fs::read(original).unwrap());
    }
}

#[test]
fn seven_large_cross_file_stream_with_empty_entries_and_partial_tail() {
    let d = tempfile::tempdir().unwrap();
    let root = d.path();
    let files = ["first", "empty", "folder", "last"].map(|name| root.join(name));
    fs::write(&files[0], vec![0x41; (9 << 20) + 101]).unwrap();
    fs::write(&files[1], []).unwrap();
    fs::create_dir(&files[2]).unwrap();
    fs::write(&files[3], vec![0x42; (10 << 20) + 13]).unwrap();
    let archive = root.join("stream.7z");
    let p = Progress::default();
    create_archive(&files, &archive, PackFormat::Seven, &p).unwrap();
    assert_eq!(p.bytes(), (19 << 20) + 114);
    let meta = sevenz_rust2::Archive::open(&archive).unwrap();
    assert_eq!(meta.blocks.len(), 1);
    assert!(meta.is_solid);
    let output = process(&archive, Action::Extract(root), &Progress::default())
        .unwrap()
        .output
        .unwrap();
    assert!(output.join("folder").is_dir());
    for original in [&files[0], &files[1], &files[3]] {
        assert!(
            fs::read(output.join(original.file_name().unwrap())).unwrap()
                == fs::read(original).unwrap()
        );
    }
}

#[test]
fn seven_cancel_after_stream_started_never_publishes_parts() {
    let d = tempfile::tempdir().unwrap();
    let source = d.path().join("large");
    fs::File::create(&source)
        .unwrap()
        .set_len(128 << 20)
        .unwrap();
    let output = d.path().join("cancel.7z");
    let p = Progress::default();
    std::thread::scope(|s| {
        let task = s.spawn(|| {
            create_with_options(
                std::slice::from_ref(&source),
                &output,
                PackFormat::Seven,
                &p,
                None,
                Some(4096),
            )
        });
        while p.bytes() == 0 && !task.is_finished() {
            std::thread::yield_now();
        }
        p.cancel();
        assert!(task.join().unwrap().is_err());
    });
    assert!(p.bytes() > 0);
    assert_eq!(fs::read_dir(d.path()).unwrap().count(), 1);
}

#[test]
fn seven_encrypted_copy_and_lzma2_keep_header_and_content_protected() {
    use sevenz_rust2::{Archive, EncoderMethod};
    let d = tempfile::tempdir().unwrap();
    let root = d.path();
    let paths = ["plain", "stored", "tail"].map(|s| root.join(s));
    fs::write(&paths[0], b"first").unwrap();
    fs::write(&paths[1], noise((5 << 20) + 137)).unwrap();
    fs::write(&paths[2], b"last").unwrap();
    let path = root.join("encrypted.7z");
    let p = Progress::default();
    create_with_options(
        &paths,
        &path,
        PackFormat::Seven,
        &p,
        Some("roundtrip"),
        None,
    )
    .unwrap();
    assert!(Archive::open(&path).is_err());
    let meta = Archive::open_with_password(&path, &"roundtrip".into()).unwrap();
    assert!((0..3).all(|i| meta.is_file_encrypted(i)));
    assert!(
        meta.blocks[1]
            .coders
            .iter()
            .any(|c| c.encoder_method_id() == EncoderMethod::ID_COPY)
    );
    assert_eq!(p.total_bytes(), Some(p.bytes()));
    let out = process_with(
        &path,
        Action::Extract(root),
        &Progress::default(),
        ReadOptions {
            password: Some("roundtrip"),
            ..Default::default()
        },
    )
    .unwrap()
    .output
    .unwrap();
    for original in &paths {
        assert!(
            fs::read(out.join(original.file_name().unwrap())).unwrap()
                == fs::read(original).unwrap()
        );
    }
}
