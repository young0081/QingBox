//! Local, opt-in benchmark. Generates only disposable data inside target/.
use anyhow::{Context, Result, ensure};
use qingbox::{Action, PackFormat, Progress, create_archive, create_zip, process};
use std::{
    fs::{self, File},
    io::{Read, Write},
    path::Path,
    process::{Command, Stdio},
    time::Instant,
};

fn generate(root: &Path, small: bool) -> Result<()> {
    fs::create_dir(root)?;
    if small {
        for i in 0..10_000 {
            fs::write(
                root.join(format!("{i:05}.txt")),
                format!("第 {i} 项\n").repeat(48),
            )?;
        }
    } else {
        let mut f = File::create(root.join("mixed.bin"))?;
        let mut block = vec![0; 1 << 20];
        let mut seed = 123_u32;
        for (i, b) in block.iter_mut().enumerate() {
            seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
            *b = if i < (1 << 19) {
                (seed >> 24) as u8
            } else {
                b"archive sample text\n"[i % 20]
            };
        }
        for _ in 0..1024 {
            f.write_all(&block)?;
        }
        f.flush()?;
    }
    Ok(())
}

fn check(original: &Path, output: &Path) -> Result<()> {
    let mut a = vec![0; 1 << 20];
    let mut b = a.clone();
    let mut count = 0;
    for item in fs::read_dir(original)? {
        let item = item?;
        let mut src = File::open(item.path())?;
        let mut dst = File::open(output.join(item.file_name()))?;
        ensure!(src.metadata()?.len() == dst.metadata()?.len());
        loop {
            let n = src.read(&mut a)?;
            if n == 0 {
                break;
            }
            dst.read_exact(&mut b[..n])?;
            ensure!(a[..n] == b[..n]);
        }
        count += 1;
    }
    ensure!(fs::read_dir(output)?.count() == count);
    Ok(())
}

// Keep the original ZIP benchmark separate. These cases exercise 7z block
// scheduling, including the old boundary at 8 MiB and the Copy fast path.
fn benchmark_seven(seven: &std::ffi::OsStr) -> Result<()> {
    for (label, files, kib) in [
        ("small", 5000, 1),
        ("batch", 96, 128),
        ("medium", 8, 16 * 1024),
        ("large", 1, 256 * 1024),
        ("packed", 1, 64 * 1024),
    ] {
        let dir = tempfile::Builder::new()
            .prefix("bench-7z-")
            .tempdir_in("target")?;
        let work = dir.path().canonicalize()?;
        let src = work.join("source");
        fs::create_dir(&src)?;
        let mut seed = 123_u32;
        let mut buf = vec![0; (kib * 1024).min(1 << 20)];
        for i in 0..files {
            let mut file = File::create(src.join(format!("{i:05}.bin")))?;
            for _ in 0..kib * 1024 / buf.len() {
                for b in &mut buf[..(kib * 512).min(1 << 19)] {
                    seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
                    *b = (seed >> 24) as u8;
                }
                file.write_all(&buf)?;
            }
        }
        if label == "packed" {
            let input = src.join("00000.bin");
            create_zip(
                std::slice::from_ref(&input),
                &src.join("data.zip"),
                &Progress::default(),
            )?;
            fs::remove_file(input)?;
        }
        let archive = work.join("data.7z");
        let progress = Progress::default();
        let start = Instant::now();
        create_archive(
            std::slice::from_ref(&src),
            &archive,
            PackFormat::Seven,
            &progress,
        )?;
        let ms = start.elapsed().as_millis();
        ensure!(progress.total_bytes() == Some(progress.bytes()));
        ensure!(
            Command::new(seven)
                .current_dir(&work)
                .args(["x", "data.7z", "-odata", "-y"])
                .stdout(Stdio::null())
                .status()?
                .success()
        );
        check(&src, &work.join("data/source"))?;
        println!(
            "7z {label} input={} output={} create_ms={ms}",
            progress.bytes(),
            archive.metadata()?.len()
        );
    }
    Ok(())
}

fn main() -> Result<()> {
    ensure!(!cfg!(debug_assertions), "请使用 --release");
    let seven = std::env::var_os("QINGBOX_7Z").context("请指定 QINGBOX_7Z")?;
    if std::env::args().nth(1).as_deref() == Some("--7z") {
        return benchmark_seven(&seven);
    }
    for small in [false, true] {
        let dir = tempfile::Builder::new()
            .prefix("bench-")
            .tempdir_in("target")?;
        let work = dir.path().canonicalize()?;
        let src = work.join("source");
        generate(&src, small)?;
        let archive = work.join("data.zip");
        let start = Instant::now();
        create_zip(std::slice::from_ref(&src), &archive, &Progress::default())?;
        println!(
            "small={small} zip={} create_ms={}",
            archive.metadata()?.len(),
            start.elapsed().as_millis()
        );
        for round in 0..=5 {
            let t = Instant::now();
            process(&archive, Action::List, &Progress::default())?;
            let listing = t.elapsed().as_micros();
            let mut times = [0; 2];
            for index in [round % 2, 1 - round % 2] {
                let out = work.join("data");
                let start = Instant::now();
                if index == 0 {
                    process(&archive, Action::Extract(&work), &Progress::default())?;
                } else {
                    ensure!(
                        Command::new(&seven)
                            .current_dir(&work)
                            .args(["x", "data.zip", "-odata", "-y"])
                            .stdout(Stdio::null())
                            .status()?
                            .success()
                    );
                }
                times[index] = start.elapsed().as_micros();
                check(&src, &out.join("source"))?;
                fs::remove_dir_all(out)?;
            }
            println!(
                "round={round} list_us={listing} qingbox_us={} 7zip_us={}",
                times[0], times[1]
            );
        }
    }
    Ok(())
}
