//! Scriptable front end. File names are OS strings. Passwords only come from a terminal.
use anyhow::{Context, Result, bail, ensure};
use qingbox::{Action, PackFormat, Progress, ReadOptions, create_with_options, process_with};
use std::{
    collections::HashSet,
    ffi::OsString,
    io::{self, Write},
    path::PathBuf,
    process::ExitCode,
};
use zeroize::Zeroizing;

const HELP: &str = "轻匣命令行    QingBox CLI
  qingbox-cli edit <原包.zip> <副本.zip> [--add 路径] [--remove 包内路径] [--rename 原路径 新路径]\n  qingbox-cli rebuild <原包.zip> <副本.zip>    仅重建有完整本地记录的普通 ZIP\n  qingbox-cli cleanup [--discard] <输出目录>    默认只统计中断任务\n  qingbox-cli list [--ask] <压缩包>...
  qingbox-cli test [--ask] <压缩包>...
  qingbox-cli extract [-o 已有目录] [--here] [--strict] [--entry 包内路径] [--ask] <压缩包>...
  qingbox-cli create [--ask] [--split-mib N] <格式> <输出文件> <输入>...
格式    zip  zip-standard  zip-store  7z  7z-fast  tar  tar.gz  tar.zst
默认解到同名新文件夹。--here 直接解到目标目录。--strict 遇到重名停止该包。
--ask 从终端隐藏输入密码。ZIP 加密文件内容，7Z 同时保护文件名。
--entry 可重复。-- 之后均按路径解释。多包中的单项失败不阻断其余项。
退出码    0 成功    1 处理失败    2 参数无效";

#[derive(Default)]
struct Args {
    files: Vec<PathBuf>,
    out: Option<PathBuf>,
    here: bool,
    strict: bool,
    ask: bool,
    split: Option<u64>,
    selected: HashSet<String>,
    plan: qingbox::ZipPlan,
}

fn parse(command: &str, mut args: impl Iterator<Item = OsString>) -> Result<Args> {
    let mut opts = Args::default();
    while let Some(v) = args.next() {
        match v.to_str() {
            Some("--") => {
                opts.files.extend(args.map(PathBuf::from));
                break;
            }
            Some("--add") if command == "edit" => opts
                .plan
                .add
                .push(args.next().context("缺少新增路径")?.into()),
            Some("--remove") if command == "edit" => opts.plan.remove.push(as_name(args.next())?),
            Some("--rename") if command == "edit" => opts
                .plan
                .rename
                .push((as_name(args.next())?, as_name(args.next())?)),
            Some("--ask") if !matches!(command, "edit" | "rebuild") => opts.ask = true,
            Some("--here") if command == "extract" => opts.here = true,
            Some("--strict") if command == "extract" => opts.strict = true,
            Some("-o" | "--output") if command == "extract" => {
                opts.out = Some(args.next().context("缺少输出目录")?.into())
            }
            Some("--entry") if command == "extract" => {
                opts.selected.insert(
                    args.next()
                        .context("缺少包内路径")?
                        .into_string()
                        .map_err(|_| anyhow::anyhow!("无效的条目名称"))?
                        .replace('\\', "/"),
                );
            }
            Some("--split-mib") if command == "create" => {
                let n = args.next().context("缺少分卷大小")?;
                let n = n.to_str().context("需要数字")?.parse::<u64>()?;
                ensure!((1..=65536).contains(&n), "分卷范围为 1 至 65536 MiB");
                opts.split = Some(n << 20);
            }
            Some(s) if s.starts_with('-') => {
                bail!("选项不适用于此命令。路径以短横线开头时请使用 --")
            }
            _ => opts.files.push(v.into()),
        }
    }
    ensure!(!opts.files.is_empty(), "请指定输入文件");
    if matches!(command, "edit" | "rebuild") {
        opts.plan.rebuild = command == "rebuild";
        ensure!(opts.files.len() == 2, "请指定原包和另存副本的名称");
    }
    if command == "create" {
        ensure!(opts.files.len() >= 3, "需要格式、输出文件及输入文件");
        let format = pack_format(&opts.files[0])?;
        ensure!(
            format.supports_password() || (!opts.ask && opts.split.is_none()),
            "只有 ZIP 和 7Z 支持加密和分卷"
        );
    }
    if let Some(out) = &opts.out {
        ensure!(out.is_dir(), "目标必须是已有目录");
    }
    Ok(opts)
}

fn as_name(value: Option<OsString>) -> Result<String> {
    value
        .context("缺少包内名称")?
        .into_string()
        .map_err(|_| anyhow::anyhow!("包内名称无效"))
}

fn pack_format(value: &std::path::Path) -> Result<PackFormat> {
    Ok(match value.to_str() {
        Some("zip") => PackFormat::Zip,
        Some("zip-standard") => PackFormat::ZipStandard,
        Some("zip-store") => PackFormat::ZipStore,
        Some("7z") => PackFormat::Seven,
        Some("7z-fast") => PackFormat::SevenFast,
        Some("tar") => PackFormat::Tar,
        Some("tar.gz") => PackFormat::TarGz,
        Some("tar.zst") => PackFormat::TarZst,
        _ => bail!("压缩格式无效"),
    })
}

fn prompt(ask: bool, confirm: bool) -> Result<Option<Zeroizing<String>>> {
    if !ask {
        return Ok(None);
    }
    let value = Zeroizing::new(rpassword::prompt_password("请输入密码    ")?);
    ensure!(!value.is_empty(), "密码不能为空");
    if confirm {
        let repeat = Zeroizing::new(rpassword::prompt_password("请再次输入    ")?);
        ensure!(repeat == value, "两次输入不一致");
    }
    Ok(Some(value))
}

fn execute(command: &str, opts: Args) -> Result<()> {
    let mut stdout = io::stdout().lock();
    if matches!(command, "edit" | "rebuild") {
        let count = qingbox::copy_zip(
            &opts.files[0],
            &opts.files[1],
            &opts.plan,
            &Progress::default(),
        )?;
        writeln!(stdout, "OK\t{count}\t{}", opts.files[1].display())?;
        return Ok(());
    }
    if command == "create" {
        let format = pack_format(&opts.files[0])?;
        let secret = prompt(opts.ask, true)?;
        let path = create_with_options(
            &opts.files[2..],
            &opts.files[1],
            format,
            &Progress::default(),
            secret.as_ref().map(|p| p.as_str()),
            opts.split,
        )?;
        writeln!(stdout, "{}", path.display())?;
        return Ok(());
    }
    let mut errors = 0;
    for path in &opts.files {
        let input = std::path::absolute(path)?;
        let parent = opts
            .out
            .as_deref()
            .or_else(|| input.parent())
            .context("无法确定输出目录")?;
        let action = match command {
            "list" => Action::List,
            "test" => Action::Test,
            _ if opts.here => Action::Here(parent, opts.strict),
            _ if opts.strict => Action::ExtractStrict(parent),
            _ => Action::Extract(parent),
        };
        if opts.ask {
            eprintln!("{}", path.display());
        }
        let secret = prompt(opts.ask, false)?;
        let options = ReadOptions {
            password: secret.as_ref().map(|p| p.as_str()),
            selected: (!opts.selected.is_empty()).then_some(&opts.selected),
            ..Default::default()
        };
        match process_with(&input, action, &Progress::default(), options) {
            Ok(report) if command == "list" => {
                writeln!(
                    stdout,
                    "{}\t{}\t{}",
                    report.format,
                    report.entries.len(),
                    path.display()
                )?;
                for item in report.entries {
                    writeln!(
                        stdout,
                        "{}\t{}\t{}",
                        if item.directory { "D" } else { "F" },
                        item.size
                            .map(|n| n.to_string())
                            .unwrap_or_else(|| "?".into()),
                        item.name
                    )?;
                }
            }
            Ok(report) => writeln!(
                stdout,
                "OK\t{}",
                report.output.as_ref().unwrap_or(path).display()
            )?,
            Err(e) => {
                errors += 1;
                eprintln!("{}\t{e:#}", path.display());
            }
        }
    }
    ensure!(errors == 0, "{errors} 个任务失败");
    Ok(())
}

fn main() -> ExitCode {
    let mut argv = std::env::args_os().skip(1);
    let command = argv.next().unwrap_or_default();
    let command = command.to_str().unwrap_or("?");
    if command == "cleanup" {
        let mut rest = argv.peekable();
        let discard = rest.peek().is_some_and(|v| v == "--discard");
        if discard {
            rest.next();
        }
        let Some(path) = rest.next() else {
            eprintln!("{HELP}");
            return ExitCode::from(2);
        };
        if rest.next().is_some() {
            eprintln!("{HELP}");
            return ExitCode::from(2);
        }
        let progress = Progress::default();
        let result = qingbox::Interrupted::scan(&PathBuf::from(path), &progress).and_then(|plan| {
            if discard {
                plan.discard(&progress)
            } else {
                Ok(plan.count())
            }
        });
        return match result {
            Ok(n) => {
                println!("{} {n}", if discard { "已清理" } else { "可清理" });
                ExitCode::SUCCESS
            }
            Err(e) => {
                eprintln!("{e:#}");
                ExitCode::FAILURE
            }
        };
    }
    match command {
        "" | "-h" | "--help" | "help" => {
            println!("{HELP}");
            return ExitCode::SUCCESS;
        }
        "-V" | "--version" => {
            println!("QingBox {}", env!("CARGO_PKG_VERSION"));
            return ExitCode::SUCCESS;
        }
        "list" | "test" | "extract" | "create" | "edit" | "rebuild" => (),
        _ => {
            eprintln!("{HELP}");
            return ExitCode::from(2);
        }
    }
    let opts = match parse(command, argv) {
        Ok(opts) => opts,
        Err(e) => {
            eprintln!("{e:#}\n{HELP}");
            return ExitCode::from(2);
        }
    };
    match execute(command, opts) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("{e:#}");
            ExitCode::FAILURE
        }
    }
}
