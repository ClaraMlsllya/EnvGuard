# EnvGuard v0.1.3 (Tauri 2)

Laravel `.env` 环境监控与安全切换桌面工具（基于 **Tauri 2 + Rust + React 19 + TypeScript + Tailwind CSS v4** 构建）。

- `DB_DATABASE=app_dev` → 开发环境（绿色，示例值，可在设置中自定义）
- `DB_DATABASE=app_prod` → 生产环境（红色，示例值，可在设置中自定义）
- 其它值 / 未设置 → 未识别环境（橙色）
- 读取 / 解析失败 → 错误态（灰色）

**只需要一个 `.env`，不需要 `.env.dev` / `.env.production` 模板。**
切换时只改写 `DB_DATABASE` 这一行，保留 BOM、CRLF/LF 换行符、注释与 `export` 前缀；切换前自动备份，切换至生产环境必须校验密码。

---

## 核心特性

### 1. 极致轻量的混合架构
- **绿色便携单文件 `.exe`**（约 5–8 MB，双击 < 300ms 秒开，无需解压等待）。
- **Rust 异步监控引擎**：本地磁盘优先 `notify` 事件监听 + 兜底心跳；WSL / UNC 网络路径（如 `\\wsl.localhost\Ubuntu-22.04\...`）自动采用低开销元数据轮询，绝不阻塞 UI 线程。
- **Win32 原生多屏流光红框 + 全屏斜向水印**：生产环境下通过原生 `UpdateLayeredWindow` 在每个显示器渲染点击穿透的流光红框与斜向半透明「生产环境」水印（零抢焦、支持显示器热插拔、可在主界面右上角快捷面板一键切换模式并实时调节透明度及是否附带库名），最小化到托盘或收起成悬浮球后默认保持常驻，也可一键临时暂停/恢复。
- **单实例互斥**：集成 `tauri-plugin-single-instance`，重复启动自动唤起并聚焦已有实例。

### 2. 安全切换与自动备份一键回滚
- **两段式防篡改切换（TOCTOU 校验）**：确认窗口期间若 `.env` 被外部编辑器修改，立即中止写入防止覆盖。
- **强制前置备份 + 原子替换**：同目录临时文件 + `fsync` + 重试原子替换 + 读回校验失败自动从备份恢复；自动保留最近 20 份备份于 `backups/<项目名>/`。
- **自动备份与一键回滚**：内置抽屉查看最近 20 份快照、预览变更键并安全回滚；回滚前自动备份当前 `.env`，回滚至生产备份同样强制校验切换密码。
- **多字段只读危险混配预警**：在不修改其它字段的前提下，自动只读扫描 `DB_HOST`、`DB_PORT`、`APP_ENV`、`APP_DEBUG`，当检测到“开发库名 + 远程/公网 `DB_HOST`”、“生产库名 + `APP_DEBUG=true`”或 `APP_ENV` 冲突时主动发出高危预警。
- **开机自启动与全局快捷键**：支持随 Windows 登录自动启动，支持自定义全局快捷键（默认 `Alt+Shift+E`）随时一键呼出主面板或收起为悬浮球。
- **便携单文件 + NSIS 中文安装向导双形态**：既可绿色免安装单文件运行，也可使用简体中文 NSIS 安装程序（安装版自动将数据隔离在 `%APPDATA%\EnvGuard`，升级卸载不丢配置与备份）。
- **签名自动更新**：内置 `tauri-plugin-updater`（Ed25519 + `requireSignedVersion` 签名版本强校验 + GitHub Releases `latest.json`）；启动静默检查（可在设置中开关）与手动一键检查。NSIS 安装版支持应用内进度条下载并自动安装重启，绿色便携版展示更新日志并一键跳转 GitHub Release 页面手动替换。
- **WSL 自动执行 `php artisan config:clear`**：识别到 `\\wsl.localhost\<distro>\...` 或 `\\wsl$\<distro>\...` 路径时，自动通过 `wsl.exe -d <distro> --cd <linux_path> --exec php artisan config:clear` 无黑框执行；检测到 `bootstrap/cache/config.php` 时提供一键“立即清除”按钮。

### 3. 现代交互与多屏悬浮球 / 动态托盘
- **无边框暗黑仪表盘**：四态环境氛围光晕、滑块式分段切换器、`DB_DATABASE` 一键复制、内嵌式毛玻璃生产密码确认窗（回车提交 + 密码显隐 + 输错抖动反馈）与设置抽屉（多 Laravel 项目候选直接点选）。
- **多屏物理像素悬浮球**：独立透明玻璃态矢量球，支持任意显示器四边半圆吸附、鼠标移入平滑弹出与移出缩回、左键就近展开、右键弹出原生快捷菜单（含“一键切回开发环境”）。
- **动态变色系统托盘**：托盘图标随环境实时切换绿/红/橙/灰，左键唤回，右键支持一键切回开发、开关生产红框、打开备份目录与退出。

---

## 数据目录与向后兼容

100% 兼容旧版 Python 生成的 `config.json`（含 PBKDF2-SHA256 200,000 次迭代密码哈希）、`backups/` 与 `switch.log`：

- 默认存放在 `EnvGuard.exe` 所在目录（绿色便携模式）；
- 若程序目录不可写，自动回退到 `%APPDATA%\EnvGuard`（Windows）。

---

## 本地开发与构建

前置要求：Node.js 20+、Rustup (`stable-x86_64-pc-windows-msvc`)、Visual Studio Build Tools（C++ 桌面开发）、WebView2 Runtime（Windows 10/11 已内置）。

```powershell
# 安装前端依赖
npm install

# 运行前端类型检查与构建
npm run build

# 运行 Rust 单元测试（55 项覆盖配置、解析、TOCTOU、WSL 路径、安全回滚、原生水印、警示并发状态、安装态判定与更新校验等）
cargo test --manifest-path src-tauri/Cargo.toml

# 启动开发模式
npm run tauri:dev

# 构建绿色便携单文件 exe（产物位于 src-tauri/target/release/EnvGuard.exe）
npm run tauri:build

# 构建简体中文 Windows NSIS 安装向导（产物位于 src-tauri/target/release/bundle/nsis/）
npm run tauri:build:nsis
```

---

## GitHub 发布与自动更新签名

推送 `v*` 标签自动触发 [.github/workflows/release.yml](.github/workflows/release.yml)：

1. 运行 `npm run build`、`cargo clippy` 与 `cargo test`；
2. 在 `windows-latest` 上校验三端版本一致性后执行构建，同时生成绿色便携单文件与中文 NSIS 安装程序；推送 `v*` 正式标签发布时要求仓库 Secrets 中配置 `TAURI_SIGNING_PRIVATE_KEY`（及可选的 `TAURI_SIGNING_PRIVATE_KEY_PASSWORD`），自动附带 `src-tauri/tauri.release.conf.json` 生成 Ed25519 `.sig` 签名与 `latest.json` 更新清单（手动 `workflow_dispatch` 调试时可无私钥构建未签名安装包）；
3. 发布 Release 资产：`EnvGuard-<tag>-windows-x64-portable.exe`、`EnvGuard-<tag>-windows-x64-setup.exe`、`EnvGuard-<tag>-windows-x64-setup.exe.sig`、`latest.json` 与 `SHA256SUMS.txt`。
