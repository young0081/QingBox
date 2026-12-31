<p align="center">
  <img src="assets/qingbox.png" width="72" height="72" alt="轻匣图标">
</p>

<h1 align="center">轻匣 QingBox</h1>

<p align="center">
  用 Rust 编写的 Windows 压缩与解压工具。可离线使用，支持批量解压、文件预览和资源管理器右键菜单。
</p>

<p align="center">
  <a href="https://young0081.github.io/QingBox/">官方网站</a> ·
  <a href="https://github.com/young0081/QingBox/releases/tag/v1.0.5">下载 v1.0.5</a> ·
  <a href="https://github.com/young0081/QingBox/releases">历史版本</a> ·
  <a href="CHANGELOG.md">版本记录</a> ·
  <a href="docs/使用说明.txt">使用说明</a> ·
  <a href="https://github.com/young0081/QingBox/issues">反馈问题</a> ·
  <a href="LICENSE">MIT 许可证</a>
</p>

![轻匣的石墨深色主窗口，左侧可切换解压、批量解压与压缩模式](docs/images/home-1.0.1.png)

## 下载与安装

适用于 **Windows x64**，已在 Windows 11 上测试。运行时需要系统中文字体和支持 OpenGL 的显卡驱动，无需另装 Rust、7-Zip 或 WebView。

| 下载 | 适合谁 | 使用方法 |
| --- | --- | --- |
| [安装版 · QingBox-Setup.exe](https://github.com/young0081/QingBox/releases/download/v1.0.5/QingBox-Setup.exe) | 希望从 Windows 11 一级右键菜单操作文件 | 运行安装器，选择安装位置和菜单选项。可从 Windows「已安装的应用」卸载 |
| [便携版 · ZIP](https://github.com/young0081/QingBox/releases/download/v1.0.5/QingBox-1.0.5-x64-portable.zip) | 想直接试用或在脚本中调用 | 解压到固定目录，运行 `QingBox.exe`。同目录的 `qingbox-cli.exe` 用于命令行 |

**v1.0.5 未做 Windows 代码签名。** 请从本仓库的 [Releases](https://github.com/young0081/QingBox/releases) 下载。可在下载目录用 PowerShell 核对 [SHA-256 清单](https://github.com/young0081/QingBox/releases/download/v1.0.5/SHA256SUMS.txt) 中的同名文件。校验和用于确认下载内容是否一致，不能验证发布者身份。

```powershell
Get-FileHash -Algorithm SHA256 .\QingBox-Setup.exe
```

Windows 11 一级菜单需要注册菜单组件，可能提示管理员确认或受系统策略限制。便携版也可在「右键菜单」中启用经典菜单，按 Shift+F10 或选择「显示更多选项」即可使用。删除或移动便携版前，请先撤销已启用的集成。

## 从旧版更新

v1.0.5 安装器支持从 v1.0.1 至 v1.0.4、v1.0.3 至 v1.0.5 的开发版，以及此前标为 v1.1.2 的原版安装包直接更新，无需卸载。详见[版本记录](CHANGELOG.md)。

退出轻匣后运行新版安装器，核对原安装位置和版本，点击「立即更新」。安装器会保留快捷方式、偏好和已启用的右键菜单。一级菜单更新可能需要 Windows 授权。便携版可在退出程序后替换同一目录中的文件，并从「右键菜单」更新原有注册。

## 常用操作

右键快捷压缩、解压为同名文件夹和解压到此处只显示进度窗，成功后自动关闭。按 Esc 或点击「取消」可中止任务。需要密码或发生错误时，小窗会显示提示。

- **设为默认应用**　在「偏好设置 → 设为默认应用」查看 26 种格式的关联状态。在兼容的 Windows 11 系统上，安装版和便携版都支持「一键关联」和「逐项确认」。勾选格式后选择操作方式，保持系统窗口在前台，按 Esc 可停止。未生效的格式会保留勾选，方便重试。若无法识别窗口，请点击「系统设置」手动选择。
- **右键快速压缩**　右键文件夹「照片」，可选“压缩为「照片.7z」”或“压缩为「照片.zip」”。单个文件也支持 7Z，例如 `笔记.txt` 会生成 `笔记.txt.7z`。7Z 使用标准档。多选、快速档、加密和分卷请使用「用轻匣压缩…」。
- **右键快速解压**　右键「照片.zip」选择“解压为「照片」”。压缩和解压遇到重名时默认自动编号，也可在偏好设置中选择「停止此包」。
- **只取一个文件**　拖入压缩包，搜索文件名。双击可预览文本或图片，右键可单独解压。搜索只过滤列表，未勾选条目时会解压整个包。
- **批量解压**　一次拖入多个压缩包。遇到密码、缺卷或损坏时，可以先处理其他包，再单独重试失败项。默认新建同名文件夹，重名时自动编号。
- **加密与分卷**　选择「压缩文件」，拖入文件或目录。ZIP 加密内容，7Z 还可加密文件名。打开分卷时，请把各卷放在一起并选择 `.001` 首卷。
- **检查完整性**　读取整个压缩包并核对格式提供的校验值，不提取到磁盘。检查通过也不能证明文件安全。
- **编辑 ZIP 副本**　普通未加密 ZIP 支持增删与改名，结果另存。中央目录损坏时，可尝试用完整的本地记录重建目录，原包保持不变。

## 格式支持

| 格式 | 浏览与解压 | 创建 |
| --- | --- | --- |
| ZIP、JAR、APK、CBZ | 常见 ZIP 压缩方法，可切换旧文件名编码 | ZIP，支持 AES-256 和分卷 |
| 7Z | 支持常见固实包、加密文件名和分卷 | 标准和快速两档，支持 AES-256 和分卷 |
| RAR、CAB | 常见 RAR4 / RAR5、RAR 分卷、常规单卷 CAB | — |
| TAR、GZ、BZ2、XZ、ZST | TAR、单文件压缩流及压缩 TAR | TAR、TAR.GZ、TAR.ZST |
| ISO、WIM、LHA、LZH | ISO 9660、单文件 WIM 及常见 LHA/LZH | — |
| CPIO、DEB、RPM | CPIO newc / crc、DEB 外层成员、常规 RPM 的 CPIO 载荷 | — |

单个任务最多处理 10 万个条目、64 GiB 展开数据和 512 卷。部分特殊压缩方法、跨盘镜像、加密组合和旧编码可能无法读取。详见[使用说明](docs/使用说明.txt)。

## 命令行

在便携版解压目录或安装目录中打开 PowerShell。下面的示例使用已有的“资料”文件夹，创建归档后检查并解压至单独的输出目录。

```powershell
.\qingbox-cli.exe create zip "备份.zip" "资料"
.\qingbox-cli.exe list "备份.zip"
.\qingbox-cli.exe test "备份.zip"
New-Item -ItemType Directory -Force "输出" | Out-Null
.\qingbox-cli.exe extract -o "输出" --strict "备份.zip"
```

创建 7Z 时，用 `create 7z` 选择标准档，或用 `create 7z-fast` 选择快速档。标准档通常能生成更小的文件，处理大目录时可能使用数 GiB 内存。

用 `--ask` 在终端中隐藏输入密码。用 `--help` 查看分卷、编辑、修复和清理等命令。退出码为 `0` 表示成功，`1` 表示执行失败，`2` 表示参数错误。

## 从源码构建

在 Windows x64 上准备 Rust 1.94 或更高版本的 MSVC 工具链、Visual Studio C++ 构建工具和 Windows SDK。进入仓库根目录后运行以下命令。

```powershell
cargo run --locked --bin qingbox
cargo test --workspace --locked
cargo build --release --locked --bins
```

桌面端和命令行程序位于 `target\release`。要生成安装器和便携包，还需 PowerShell 7、Python 3.11 或更高版本、Windows SDK 的 MakeAppx、Windows tar、7-Zip，以及 Rust 的 rustfmt 和 Clippy 组件。

```powershell
pwsh -File scripts/release.ps1
```

脚本会执行格式检查、Clippy、工作区测试和互操作测试，再将构建产物与校验清单写入 `dist`。

## 反馈与许可

请在 [Issues](https://github.com/young0081/QingBox/issues) 中提供 Windows 版本、归档格式、复现步骤和错误提示。默认应用设置失败时，可在该窗口点击「复制诊断」，检查内容后粘贴到反馈中。请勿上传密码、个人文件或含隐私的路径。

轻匣采用 [MIT 许可证](LICENSE)。第三方组件各自保留原许可，发行包在 `Notices` 目录中提供许可声明、依赖清单和相关源码。

如果轻匣帮到了你，可以通过[爱发电](https://afdian.com/a/qnqinghe?utm_source=copylink&utm_medium=link)支持开发。赞助完全自愿。
