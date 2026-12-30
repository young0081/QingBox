use qingbox::{
    Action, PackFormat, Progress, ReadOptions, create_archive, create_with_options, process,
    process_with,
};
use std::{collections::HashSet, fs, io::Read};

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
