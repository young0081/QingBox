# 轻匣官网

[访问官网](https://young0081.github.io/QingBox/) · [查看下载文件](https://github.com/young0081/QingBox/releases/latest)

官网源码和素材都在 `website/public/`。页面使用相对路径，可部署在项目子目录下。没有前端构建步骤，也不需要 Rust、Node.js 或 API 密钥。安装包和便携包由 GitHub Releases 提供。

## 在本地预览

在仓库根目录启动静态服务器，然后用浏览器打开 <http://127.0.0.1:8080/>。直接用文件协议打开时，浏览器可能阻止 SVG 图标加载。

```powershell
python -m http.server 8080 --bind 127.0.0.1 --directory website/public
```

## 发布网页改动

GitHub Pages 使用 `gh-pages` 分支的根目录。请在完整克隆的仓库中将官网改动提交到 `main`，再从仓库根目录执行以下命令。

```powershell
git push origin main
.\website\deploy.ps1
```

脚本使用 `git subtree split` 提取当前提交下的 `website/public/`，只推送它的内容。不会切换工作分支或强制覆盖历史。请在 `main` 维护网页，不要直接编辑发布分支。

## 搜索引擎收录

保留首页的 `msvalidate.01` 标记，供 Bing 站长工具复核网站所有权。站点地址为 `https://young0081.github.io/QingBox/`。网站地图 `public/sitemap.xml` 只列出独立页面，首页的功能介绍、下载和常见问题都是同一页的锚点。新增独立页面时请同步更新地图。

首页在 HTML 中提供软件结构化数据，下载地址指向最新正式版的安装程序。若安装程序改名，需同时更新结构化数据和网页下载逻辑。

## 版本和下载

页面打开时会向公开的 GitHub Releases 接口查询最新正式版。标签采用 `v主版本.次版本.修订号`。发布附件需包含以下文件，两个软件包都应提供 GitHub 返回的 SHA-256 摘要。

- `QingBox-Setup.exe`
- `QingBox-版本号-x64-portable.zip`，文件名中的版本号不带 v
- `SHA256SUMS.txt`

附件齐全后，页面会同步显示版本、发布时间（北京时间）、文件大小、校验值、下载链接和发布说明首段。禁用脚本、接口不可用或附件未传完时，读者仍能使用 `index.html` 内置的下载信息。更新静态备用版本时，应一并替换链接、摘要、发布日期、大小、签名提示及更新日志，核对后重新发布。

性能区只展示轻匣自身的测试数据。目前使用 v1.0.5-dev.2 在同一个 Rust 工程上分别运行 7Z 标准档和 ZIP 快速档的单次结果。图中紫色部分代表归档占原始体积的比例，平均速度按未舍入的输入字节数和耗时计算。下载版本更新时不改动这组数据。复测后请同时更新环境、样本、档位、日期、测量方法及结果。
