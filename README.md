<div align="center">

<img src="frontend/src/assets/dba-workbench-icon.svg" alt="" width="72">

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

## 源码目录

| 目录 | 内容 |
| --- | --- |
| `frontend/` | React 前端、Vitest 测试和 Playwright 浏览器测试 |
| `src-tauri/` | Rust 桌面程序、浏览器服务及测试，迁移 SQL 放在 `migrations/`，内嵌资源放在 `resources/` |
| `packaging/windows/` | 安装包、预览引擎与发布说明的构建脚本 |
| `vendor/kkFileView/` | 构建预览引擎所需的 Git 子模块 |
| `docs/screenshots/` | 项目说明配图 |
| `.github/workflows/` | 备用 Windows 发布流程 |

源码模式首次启动时会创建本地数据目录。`server/`、`.runtime/`、编译产物和测试输出均不提交到 Git。

## 从源码运行

原生桌面和浏览器共用 Rust 业务逻辑、SQLite 数据库和同一套前端。Tauri 窗口使用系统 WebView2，本机浏览器通过内置 HTTP 服务访问，两种模式运行时均无需另装 Python。从源码构建需要 Windows x64、PowerShell 7.4+、Rust MSVC 工具链和 Node.js 22.12+（推荐 24.x）。首次拉取或前端更新后，请先构建前端，再编译桌面程序。已发布安装包以对应版本说明为准。

```powershell
git clone --recurse-submodules https://github.com/Rainues412/dba-workbench.git
Set-Location dba-workbench
Push-Location frontend
npm ci
npm run build
Pop-Location
cargo build --release --locked --manifest-path src-tauri/Cargo.toml
& .\src-tauri\target\release\dba-workbench-tauri.exe --source-root $PWD.Path
```

该入口沿用源码目录的 `server/workspace.db`、`.runtime/webview`、启动偏好及目录授权。旧版宿主依赖已移除的源码路径，升级时请同步替换快捷方式指向的 EXE。数据库迁移、个人资料、保险箱加密、备份、密保和文件能力均由 Rust 提供，两种模式共用 `src-tauri/migrations` 中的 SQL，升级前保留旧库副本并拒绝未来版本数据库。

「设置 → 窗口与启动」可调整开机自启、静默启动、关闭时最小化到托盘及**浏览器访问**。开机自启同步 Windows 启动应用状态，在系统中禁用后会显示关闭，可从工作台重新开启。浏览器访问默认关闭。开启时由工作台启动内置服务。可选择系统默认浏览器、检测到的浏览器或手动选择 EXE。开启后下次正常启动自动打开所选浏览器，关闭后下次启动恢复 Tauri 窗口；静默启动仍驻留托盘。服务只监听本机回环地址，与原生桌面使用同一数据库。服务启动失败时会退回桌面窗口。

旧版本下载的浏览器组件保留在原处，新版不再加载它。Java、LibreOffice 和 kkFileView 继续随主安装包提供，不随浏览器服务拆分；它们仍是安装包体积的主要来源。LibreOffice 自带的内部 Python 支持文件随引擎保留，工作台桌面核心不调用它们。

「设置 → 通知」可启用 Windows 系统通知、钉钉通知，并设置每日提醒时间（默认 09:30，按 Windows 本地时间）。提醒时间调整后点击「应用」才生效，编辑过程中不触发重发，未应用就关闭设置会保留原时间。未完成任务在截止前一天、截止当天及逾期后的每天提醒；正常调度下，同一任务每个渠道每天发送一次，当日错过时间会在工作台运行后补发。修改截止日期后重新安排，完成或删除任务后取消。调度由原生托盘宿主执行，浏览器访问沿用同一后台；完全退出或电脑睡眠时暂停，不逐日补发历史提醒。

钉钉首次填写企业内部应用的 Client ID、Client Secret、RobotCode 和接收手机号，开通机器人发送消息权限 `qyapi_robot_sendmsg` 及根据手机号获取成员基本信息权限 `qyapi_get_member_by_mobile`；通讯录授权范围须包含接收人，应用需已发布且接收人在可用范围内。密钥由当前 Windows 账户加密保存。眼睛按钮仅显示本次输入的密钥，已保存的密钥只显示遮罩，留空沿用原值；换机或更换 Windows 账户后需重新填写。Windows 和钉钉开关切换后立即保存，「完成」只关闭设置窗口。Windows 开启后即可测试。钉钉先开启开关解锁表单，点击「发送测试消息」后自动获取访问令牌、按手机号查询 UserID 并发送单聊测试消息；钉钉受理后才允许「保存」并启用通知，修改任一钉钉字段后需重新测试。保存后任务提醒直接使用绑定的 UserID，不重复查手机号；手机号由当前 Windows 账户加密保存在本机，保存后及重新打开设置时会显示；更换失败保留原绑定。访问令牌由工作台按有效期自动获取和刷新，无需填写 CorpId、AgentId 或手工查找 UserID。关闭钉钉开关立即停用，未保存即关闭设置会丢弃该草稿。通知配置生效后立即重新检查前一天、当天及逾期任务。重新开启 Windows 或钉钉通知时，对应渠道会重新提醒；钉钉配置更新并保存后重新发送钉钉提醒。修改每日提醒时间后，所有已开启渠道均重新提醒，包含当天已成功提醒的任务。钉钉开关与表单分别保存：已保存有效配置时，重新开启立即恢复通知；首次填写或修改表单仍需测试成功后点击「保存」生效。可发送测试消息，发送记录显示实际提交结果，失败可重试。Windows 通知使用现有安装快捷方式的应用标识；系统免打扰、通知关闭等可能影响弹出，系统提交成功和钉钉受理均不代表用户已读。

通知迁移前自动保留 `workspace.before-task-notifications.db`，提醒重检升级前保留 `workspace.before-notification-recheck.db`，草稿测试升级前保留 `workspace.before-notification-draft-tests.db`，手机号回显升级前保留 `workspace.before-notification-phone-display.db`，配置重检升级前保留 `workspace.before-notification-settings-recheck.db`；需要回退程序时，完全退出工作台并保管当前数据库，再使用该备份还原升级前数据库。备份不包含升级后的新增或修改。

离线恢复不依赖 Python。完全退出工作台，将恢复私钥放回数据库目录，在 PowerShell 执行以下命令，按提示隐藏输入两遍新主密码。恢复只重包数据密钥，保留保险箱内容并清除旧会话；实际命令也可在保险箱恢复窗口查看。

```powershell
& '工作台 EXE 的完整路径' --recover-vault --data-dir 'workspace.db 所在文件夹' | Out-Host
& '工作台 EXE 的完整路径' --verify-recovery-key --data-dir 'workspace.db 所在文件夹'
& '工作台 EXE 的完整路径' --backup-recovery-key --data-dir 'workspace.db 所在文件夹' --output '独立备份文件夹'
```

如需在源码模式预览 Office、PDF 等文件，可通过 `DBA_FILE_VIEWER_HOME` 指向已构建的查看器目录。[查看器构建脚本](packaging/windows/build-file-viewer.ps1)

### 测试与构建

在仓库根目录用 PowerShell 7.4+ 执行。前端使用 Vitest，Rust 测试覆盖业务逻辑、数据库升级、旧版加密格式和 HTTP 接口。最后一条命令在隔离数据目录中启动内置服务，并用 Playwright 驱动 Edge。可将 `DBA_TEST_BROWSER` 设为其他 Chromium 内核浏览器的 EXE 绝对路径。

```powershell
Push-Location frontend
npm ci
npm test
npm run build
Pop-Location
cargo test --release --locked --manifest-path src-tauri/Cargo.toml
cargo test --release --locked --manifest-path src-tauri/Cargo.toml browser::contract_tests::playwright -- --exact --ignored --nocapture
```

前端构建输出到 `frontend/dist`。执行 Rust 测试及编译桌面程序前需先生成该目录。验证真实 Office 文件转换时，先设置 `DBA_FILE_VIEWER_HOME`，再执行上述 Rust 测试。

Windows [构建脚本](packaging/windows/build-installer.ps1) 使用 Cargo 和 Inno Setup 生成安装包。Rust Release EXE 内嵌前端和本机浏览器服务，安装包另含完整预览引擎及 WebView2 引导程序。[预览引擎裁剪脚本](packaging/windows/trim-viewer-platforms.ps1) 仅移除 Windows 无法使用的 Linux JavaCPP 二进制依赖，并校验保留库及预览资产。发布说明由 [PowerShell 脚本](packaging/windows/release-notes.ps1) 从 `CHANGELOG.md` 中提取。

## 反馈与贡献

欢迎提交 Pull Request，或到 [GitHub Issues](https://github.com/Rainues412/dba-workbench/issues) 反馈问题。分享日志和截图前，请移除敏感数据。
