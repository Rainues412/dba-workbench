<div align="center">

<img src="frontend/src/assets/dba-workbench-icon.svg" alt="" width="72">

# DBA 工作台

面向数据库工程师的 Windows 桌面应用，集中管理脚本、笔记、任务、客户项目和凭据。

[下载安装](https://github.com/Rainues412/dba-workbench/releases/latest) · [功能概览](#功能概览) · [从源码运行](#从源码运行) · [更新日志](CHANGELOG.md) · [问题反馈](https://github.com/Rainues412/dba-workbench/issues)

[![最新发布版本](https://img.shields.io/github/v/release/Rainues412/dba-workbench)](https://github.com/Rainues412/dba-workbench/releases/latest)
[![支持平台 Windows x64](https://img.shields.io/badge/platform-Windows%20x64-4c79c3)](#安装与使用)

</div>

## 界面预览

截图来自 `main` 分支的 Windows 桌面应用，内容为演示数据。

![工作台总览，展示资产统计、近期任务和数据库类型分布](docs/screenshots/desktop-overview.png)

<details>
<summary>查看客户项目界面</summary>

![客户项目清单，展示多个群聊、项目负责人和职责标签](docs/screenshots/customer-projects.png)

</details>

## 功能概览

| 模块 | 可以做什么 |
| --- | --- |
| 脚本库 | 按数据库和用途整理运维脚本，筛选并预览脚本文本。 |
| 知识库 | 整理排障记录和技术文档，预览 PDF、Office 和 Markdown。 |
| 资源中心 | 管理安装包、工具和常用链接，支持从授权目录批量导入。 |
| 任务管理 | 设置优先级和截止日期，跟踪待办、逾期及已归档任务。 |
| 客户项目 | 按客户管理项目、群聊和负责人，支持搜索和行内编辑。 |
| 密码保险箱 | 用主密码解锁加密凭据，支持自动备份、本机恢复和换机导入。 |

## 安装与使用

1. 从 [Releases](https://github.com/Rainues412/dba-workbench/releases/latest) 下载 Windows 10/11 x64 安装包和同名的 `.sha256` 文件。
2. 校验后运行安装包。系统缺少 WebView2 时，安装程序会联网安装。
3. 从开始菜单或桌面快捷方式打开工作台，无需注册。首次使用保险箱时，请设置主密码（至少 6 位）和密保问题。

当前安装包未签名。覆盖安装前，请从托盘退出并[备份数据](#数据与隐私)。

<details>
<summary>校验安装包</summary>

将两个文件放在同一目录，在该目录打开 PowerShell。以 v2.0.4 为例，其他版本请替换文件名。

```powershell
$file = 'DBA-Workbench-Setup-2.0.4-x64.exe'
$expected = ((Get-Content -LiteralPath "$file.sha256" -Raw).Trim() -split '\s+')[0]
(Get-FileHash -LiteralPath $file -Algorithm SHA256).Hash -eq $expected
```

返回 `True` 表示校验通过。

</details>

<details>
<summary>浏览器访问与任务提醒</summary>

- **浏览器访问**　在「设置 → 窗口与启动」开启浏览器访问，选择浏览器后从托盘退出并重启。关闭后重启可恢复桌面窗口。服务仅限本机访问。[v2.0.4](https://github.com/Rainues412/dba-workbench/releases/tag/v2.0.4) 首次开启需下载同版本组件，当前源码已内置。
- **任务提醒**　在「设置 → 通知」开启 Windows 或钉钉通知。默认每天 09:30 提醒次日到期、当天到期和已逾期的任务。修改时间后点击「应用」。提醒期间请保持工作台运行。
- **钉钉配置**　为企业内部应用开通 `qyapi_robot_sendmsg` 和 `qyapi_get_member_by_mobile` 权限，授权范围需包含接收人。填写 Client ID、Client Secret、RobotCode 和接收手机号，点击「发送测试消息」。收到消息后点击「保存」。

</details>

## 数据与隐私

- 数据保存在本机 SQLite 数据库。安装版默认使用 `%LOCALAPPDATA%\DBA Workbench\data\workspace.db`，源码版使用 `server/workspace.db`。卸载默认保留数据。
- 目录导入只记录索引和路径，预览与复制时读取源文件。备份工作台时，请另行保管原始脚本和文档。
- 从托盘退出后再复制 `workspace.db`。若有 `workspace.db-wal` 和 `workspace.db-shm`，请一并保留。恢复私钥与数据库副本分开存放。

<details>
<summary>保险箱备份、本机恢复与换机导入</summary>

在「设置 → 密码库安全 → 备份与恢复」点击「手动备份」。确认列表新增记录后，分别打开备份目录和密钥目录，分开保存 `.age` 备份与对应的 `.key` 密钥。

默认每 24 小时自动备份一次。自动和手动备份合计保留最近 10 份，恢复前的安全备份另保留 5 份。

**恢复或导入会替换当前凭据，请先核对条目和数量。**

- 本机恢复时，选择备份，验证当前主密码后点击「确认恢复」。
- 换机时，在新电脑设置主密码，点击「导入」，验证新主密码后选择旧电脑的 `.age` 和 `.key` 文件。

</details>

<details>
<summary>忘记主密码时如何恢复</summary>

先在「忘记主密码」中尝试密保验证。离线重置需使用与数据库匹配的 `.pem` 私钥，不能使用换机导入的 `.key` 文件。

从托盘退出并备份数据库。在 PowerShell 中指定路径，以下为安装版默认值。

```powershell
$exe = Join-Path $env:LOCALAPPDATA 'Programs\DBA 工作台\DBA工作台.exe'
$data = Join-Path $env:LOCALAPPDATA 'DBA Workbench\data'
```

平时备份密钥时，将 `E:\DBA-Recovery` 换成数据目录外的独立文件夹。

```powershell
& $exe --backup-recovery-key --data-dir $data --output 'E:\DBA-Recovery' | Out-Host
```

重置前，确认数据目录中有配套的 `.vault_recovery_private.pem` 和 `.vault_recovery_public.pem`，再验证密钥。

```powershell
& $exe --verify-recovery-key --data-dir $data | Out-Host
```

确认输出 `Recovery key verified` 且保险箱数量大于 0 后，再执行重置。

```powershell
& $exe --recover-vault --data-dir $data | Out-Host
```

按提示输入两遍新主密码。看到「主密码已重置」后，重新打开工作台并解锁。

</details>

## 从源码运行

<details>
<summary>源码目录</summary>

| 目录 | 内容 |
| --- | --- |
| `frontend/` | React 前端、Vitest 和 Playwright 测试 |
| `src-tauri/` | Rust 桌面程序、浏览器服务和 SQLite 迁移 |
| `packaging/windows/` | Windows 构建与打包脚本 |
| `vendor/kkFileView/` | 预览静态资源和 LibreOffice Portable 的固定版本来源 |
| `docs/screenshots/` | 界面截图 |
| `.github/workflows/` | Windows 发布流程 |

</details>

准备 Windows x64、Git、PowerShell 7.4+、Node.js 22.12+（推荐 24.x）、Rust MSVC 工具链和 WebView2。

在项目存放目录打开 PowerShell，拉取源码并构建前端。

```powershell
git clone --recurse-submodules https://github.com/Rainues412/dba-workbench.git
Set-Location dba-workbench
npm --prefix frontend ci
npm --prefix frontend run build
```

确认已生成 `frontend/dist/index.html`，在仓库根目录编译并启动桌面程序。

```powershell
cargo build --release --locked --manifest-path src-tauri/Cargo.toml
& .\src-tauri\target\release\dba-workbench-tauri.exe --source-root $PWD.Path
```

设置过 `CARGO_TARGET_DIR` 时，请改用该目录下的 `release\dba-workbench-tauri.exe`。EXE 内嵌前端，修改界面后需重新构建前端和 EXE。

<details>
<summary>测试与构建</summary>

在仓库根目录执行。最后一条命令使用临时数据库启动浏览器服务，默认用 Edge 运行 Playwright 测试。

```powershell
npm --prefix frontend test
cargo test --release --locked --manifest-path src-tauri/Cargo.toml
cargo test --release --locked --manifest-path src-tauri/Cargo.toml browser::contract_tests::playwright -- --exact --ignored --nocapture
```

[打包脚本](packaging/windows/build-installer.ps1)使用 Inno Setup 生成安装包，随程序提供阅读器和 LibreOffice Portable。Rust 在本机按格式调度预览，无需启动 Java 服务。PDF 和 XLSX 分别使用 PDF.js 和 Luckysheet。Word 文档优先使用已安装的 Microsoft Word，未安装时由 LibreOffice 转换。PPT 转为 PDF，XLS 转为带工作表导航的 HTML。

源码版首次使用时，从仓库根目录准备预览资源。已准备好资源时只需在启动或测试前设置环境变量。旧版仅带 JAR 的目录需要重新生成，请使用新的空路径。

```powershell
git submodule update --init --recursive
$env:DBA_FILE_VIEWER_HOME = Join-Path $PWD '.runtime\local-viewer'
.\packaging\windows\build-file-viewer.ps1 -SourceDirectory .\vendor\kkFileView -Destination $env:DBA_FILE_VIEWER_HOME
```

设置后运行上述 Rust 和 Playwright 测试会一并验证实际转换和嵌入阅读。安装版自动查找 EXE 旁的 `file-viewer` 目录。关闭浏览器访问后，桌面窗口仍可使用本机预览。

</details>

## 反馈与贡献

欢迎提交 Pull Request。通过 [GitHub Issues](https://github.com/Rainues412/dba-workbench/issues) 反馈问题时，请附上版本、复现步骤和报错信息，并隐去敏感数据。

<details>
<summary>常见问题</summary>

| 现象或报错 | 原因与处理 |
| --- | --- |
| 校验返回 `False` | 文件不匹配或下载不完整。停止安装，重新下载同一版本的 EXE 和校验文件。 |
| Windows 提示发布者未知 | 当前安装包未签名。确认下载来源并校验文件。 |
| 关闭窗口后仍在运行 | 默认关闭到托盘。需要完全退出时，在托盘菜单选择「退出」。 |
| 通知发送成功但未收到 | 系统提交或平台受理不代表送达。检查 Windows 免打扰设置，或核对钉钉接收人和应用授权范围。 |
| 数据文件夹不存在 `workspace.db` | `--data-dir` 应指向数据库所在文件夹，请核对安装版与源码版的数据路径。 |
| 恢复密钥与当前保险箱不匹配 | 私钥与数据库不配套。保留现有文件，查找对应的 `.pem` 备份。 |
| 数据库版本高于程序支持的版本 | 使用匹配的新版程序。需要回退时，先保留当前数据库，再配合旧版程序恢复升级前对应的 `workspace.before-*.db`。该副本不含升级后的修改。 |

</details>
