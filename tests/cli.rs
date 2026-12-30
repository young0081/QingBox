use std::{fs, process::Command};
#[test]
fn cli_runs_without_a_window_and_preserves_user_data() {
    let d = tempfile::tempdir().unwrap();
    let run = |args: &[&str], code| {
        let out = Command::new(env!("CARGO_BIN_EXE_qingbox-cli"))
            .args(args)
            .current_dir(d.path())
            .output()
            .unwrap();
        assert_eq!(
            out.status.code(),
            Some(code),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8(out.stdout).unwrap()
    };
    fs::write(d.path().join("文件 A.txt"), "第一项").unwrap();
    fs::write(d.path().join("另一个"), "第二项").unwrap();
    run(
        &[
            "create",
            "--split-mib",
            "1",
            "zip",
            "资料.zip",
            "文件 A.txt",
            "另一个",
        ],
        0,
    );
    assert!(run(&["list", "资料.zip.001"], 0).contains("文件 A.txt"));
    assert!(run(&["test", "不存在.zip", "资料.zip.001"], 1).contains("OK"));
    run(&["extract", "--entry", "文件 A.txt", "资料.zip.001"], 0);
    assert_eq!(
        fs::read_to_string(d.path().join("资料/文件 A.txt")).unwrap(),
        "第一项"
    );
    assert!(!d.path().join("资料/另一个").exists());
    run(&["extract", "--strict", "资料.zip.001"], 1);
    run(
        &["create", "--password", "secret", "zip", "new.zip", "另一个"],
        2,
    );
    run(
        &["create", "--split-mib", "1", "tar", "new.tar", "另一个"],
        2,
    );
    assert!(!d.path().join("new.zip").exists());
}
