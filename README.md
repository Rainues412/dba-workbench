<div align="center">

<img src="assets/dba-workbench-icon.svg" alt="" width="72">

# DBA 工作台

面向数据库工程师的 Windows 本地工作台，集中管理运维资料、任务、客户项目和凭据。

[下载安装](https://github.com/Rainues412/dba-workbench/releases/latest) · [功能概览](#功能概览) · [从源码运行](#从源码运行) · [问题反馈](https://github.com/Rainues412/dba-workbench/issues)

[![最新发布版本](https://img.shields.io/github/v/release/Rainues412/dba-workbench)](https://github.com/Rainues412/dba-workbench/releases/latest)
[![支持平台 Windows x64](https://img.shields.io/badge/platform-Windows%20x64-4c79c3)](#安装与使用)

</div>

## 界面预览

工作台总览（演示数据）

![工作台总览，展示资产统计、近期任务和数据库类型分布](docs/screenshots/workbench-overview.png)

<details>
<summary>查看客户项目界面</summary>

![客户项目清单，展示群聊平台、多人负责人和职责标签](docs/screenshots/customer-project-list.png)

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

### 最近更新

`v2.0.3` 改进工作台总览的缩放与数据库分布展示，统一删除确认和目录导入反馈，完善本机个人资料升级及保险箱恢复流程，并精简后端运行依赖。详细变化见 [更新日志](CHANGELOG.md#203---2026-11-30)。

## 安装与使用

1. 从 [GitHub Releases](https://github.com/Rainues412/dba-workbench/releases/latest) 下载 Windows 10/11 x64 安装包及 `.sha256` 文件，用 `Get-FileHash -Algorithm SHA256` 校验后安装。
2. 从桌面快捷方式启动。窗口关闭后默认驻留托盘，可从快捷方式或托盘重新打开。停止服务时，在托盘选择「退出」。
3. 首次使用密码保险箱时，按提示设置主密码和密保问题。

保险箱主密码至少 6 位。忘记主密码时可从恢复窗口查看密保及离线恢复指引；请提前妥善保管恢复密钥。

安装包未签名，Windows 可能提示发布者未知。覆盖安装前请从托盘退出并备份数据，卸载默认保留数据。安装版功能以对应发布说明为准。

## 数据与隐私

- 工作台仅供本机访问，使用 SQLite 存储数据。安装版数据目录为 `%LOCALAPPDATA%\DBA Workbench\data`，源码版默认为 `server`。
- 桌面工作台使用本机会话，无需账号和登录密码。个人资料的显示名称、头像及简介保存在本机；显示名称留空时统一显示“本机用户”。保险箱主密码独立保留。
- 旧库升级会清除旧用户名与登录密码哈希、作废旧会话，并保留原有内部 ID、个人资料、保险箱密文及所有数据关联。升级前自动在数据库同目录保留 `workspace.before-local-profiles.db`；需要回滚时，退出工作台后将此副本与旧版程序一起恢复。该副本包含旧凭据，仅用于恢复，请按数据库备份保管。开发模式的手动认证仅供隔离调试使用。
- 备份整个工作台前，请从托盘退出，再复制 `workspace.db`。如已创建保险箱，请同时保管主密码恢复密钥 `.vault_recovery_private.pem` 和 `.vault_recovery_public.pem`，私钥与数据库副本分开放置。

### 密码保险箱备份

从「设置 → 密码库安全 → 备份与恢复」打开备份目录或创建加密备份。源码版备份存于项目根目录下的 `backups`。自动备份默认每 24 小时运行，自动和手动备份合计默认保留最近 10 份；每次自动或手动备份成功写入后，按时间清理超出保留数量的旧备份。恢复前安全备份独立保留最新 5 份，在新安全备份成功写入后清理，不计入自动和手动备份数量。

- **本机恢复**时，在备份列表选择「恢复」，验证当前主密码后确认。
- **换机导入**前，先在新电脑设置主密码。选择「导入」，验证主密码后选取旧电脑的 `.age` 备份和对应的 `.key` 恢复密钥。备份和密钥请分开保管。

## 从源码运行

需要 Windows x64 和 Python 3.12 x64。仓库包含生产前端，重新构建前端时需要 Node.js 22.12+（推荐 24.x）。

```powershell
git clone --recurse-submodules https://github.com/Rainues412/dba-workbench.git
Set-Location dba-workbench
py -3.12 -m venv .runtime\.venv
.\.runtime\.venv\Scripts\python.exe -m pip install -r server\requirements.txt
.\.runtime\.venv\Scripts\pythonw.exe tools\windows\launch_dba_workbench.py
```

启动器使用 WebView2，缺少运行时则回退到浏览器。「设置 → 窗口与启动」可调整开机启动、静默启动和关闭时最小化到托盘。

如需在源码模式预览 Office、PDF 等文件，可通过 `DBA_FILE_VIEWER_HOME` 指向已构建的查看器目录。[查看器构建脚本](packaging/windows/build-file-viewer.ps1)

<details>
<summary>Tauri 桌面宿主开发预览</summary>

需要 Windows Rust MSVC 工具链和前端依赖。预览使用独立的数据库和 WebView2 配置。

Rust 宿主已接入数据库升级，编译时嵌入与 Python 服务共用的 SQL 迁移，保留旧库升级前备份并拒绝未来版本数据库。目前预览仍依赖 Python 提供页面、会话、保险箱和部分本机能力，尚未切换为无 Python 的安装版。

```powershell
cargo build --locked --manifest-path src-tauri/Cargo.toml
.\.runtime\.venv\Scripts\python.exe tools/windows/launch_dba_workbench_tauri.py --executable src-tauri/target/debug/dba-workbench-tauri.exe --work-dir '<现有测试目录>'
```

</details>

### 测试与构建

```powershell
.\.runtime\.venv\Scripts\python.exe -m pip install -r server\requirements-dev.txt
.\.runtime\.venv\Scripts\python.exe -m pytest

Push-Location frontend
npm ci
npm test -- --run
npm run build
Pop-Location
```

前端构建输出到 `server/frontend_dist`。Windows 安装包使用 [构建脚本](packaging/windows/build-installer.ps1) 生成。

运行依赖使用基础版 Uvicorn；开发热重载使用的 `watchfiles` 单独列在 `server/requirements-dev.txt`，开发调试前请安装该清单。

## 反馈与贡献

欢迎提交 Pull Request，或到 [GitHub Issues](https://github.com/Rainues412/dba-workbench/issues) 反馈问题。分享日志和截图前，请移除敏感数据。
