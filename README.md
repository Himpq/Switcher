# Switcher

面向 Windows 的轻量级多平台 AI IDE / CLI 账号切换、配额监控与本地 Token 用量统计桌面工具，基于 **Tauri v2 + Vue 3 + Rust** 构建。

> **Author Himpq | Cowork with Gemini, Deepseek, MiniMax M4**

![Switcher 实拍预览](docs/preview/hero-shot.jpg)

---

## 支持平台

| 平台 | 账号登录 / 导入 | 切号与启动 | 配额与状态 |
| :--- | :--- | :--- | :--- |
| **Codex** | 浏览器 OAuth / 读取 `~/.codex/auth.json` | 写回凭据并可选自动启动 Codex | 5h 额度、周额度、套餐识别 |
| **Antigravity** | 浏览器 OAuth / Refresh Token（单条・批量・JSON）/ 读取本机凭据 | 写入系统凭据与回退配置，自动兼容 `agy-capsule` 调试参数 | 5h 额度、周额度、Gemini / Claude 分模型明细 |
| **Qoder / Qoder CN** | 浏览器 OAuth / 读取 CLI & Desktop 本机凭据 | 写回本机凭据与加密配置 | Credits 额度、重置周期 |
| **WorkBuddy** | 浏览器 OAuth / 读取本机客户端凭据 | 写回本机加密凭据 | 积分额度（`x / N`）与资源明细 |

---

## 核心功能

- **多浏览器 OAuth 与链接复制**：授权时可呼出 Windows 原生「打开方式」弹窗自由选择浏览器，或直接复制验证链接手动打开。
- **Antigravity Refresh Token 登录**：支持单条 `1//...`、多行文本（`邮箱----1//...`）以及 JSON 格式批量换取凭据。
- **局部加密笔记卡（DPAPI）**：右键任意账号卡片可翻开独立笔记面板，使用 Windows DPAPI 对当前系统用户加密保存账号、密码、**2FA TOTP 实时动态码**与备注。
- **右上角隐私开关**：左键一键遮罩敏感信息，右键可自由勾选隐藏项（邮箱 / 备注 / 头像 / 代理）。
- **本地 Token 统计**：按今日 / 7 天 / 30 天聚合本地 Codex（`.jsonl` / `.jsonl.zst`）与 Antigravity（只读 SQLite 对话库）用量、缓存命中率与参考费用。
- **网络与体验细节**：
  - 支持全局出口代理与**分账号独立查询代理**（HTTP / SOCKS5）
  - 支持从本机 **Cockpit Tools**（`~/.antigravity_cockpit`）一键导入并自动去重
  - 支持系统托盘常驻、免管理员提权的 **Windows 开机自启**、明暗主题切换与窗口尺寸记忆

---

## 界面预览

![Switcher Codex 界面](docs/preview/preview-main.png)

<details>
<summary>展开更多主题预览</summary>

| Antigravity（暗色） | Antigravity（亮色） |
| :---: | :---: |
| ![Antigravity Dark](docs/preview/antigravity-dark.png) | ![Antigravity Light](docs/preview/antigravity-light.png) |

| Codex（暗色） | Codex（亮色） |
| :---: | :---: |
| ![Codex Dark](docs/preview/codex-dark.png) | ![Codex Light](docs/preview/codex-light.png) |

</details>

---

## 本地开发与构建

### 环境要求

- **Node.js** 18+
- **Rust**（1.77.2+）与 **Visual Studio C++ Build Tools**（Windows）
- **WebView2 Runtime**（Windows 11 及较新 Windows 10 已内置）

### 常用命令

```bash
# 安装前端依赖
npm install

# 启动桌面端开发模式
npm run tauri dev

# 仅构建前端并做类型检查
npm run build

# 运行 Rust 单元测试
cargo test --manifest-path src-tauri/Cargo.toml

# 构建 Release 独立可执行文件（不打安装包）
npm run tauri -- build --no-bundle
```

---

## 数据与隐私说明

- 所有账号凭据、配额缓存、Token 统计缓存均保存在本机 `~/.switcher/` 目录中，不上传任何第三方服务器。
- 账号卡片上的加密笔记由 Windows DPAPI（`CryptProtectData`）绑定当前 Windows 登录用户加密后写入 `note.bin`。

---

## 参考开源项目

- **[Cockpit Tools (`jlcodes99/cockpit-tools`)](https://github.com/jlcodes99/cockpit-tools)** — 参考本机凭据解析与导入、多平台配额与切号逻辑、Refresh Token 登录及 Token 用量统计思路。
- **[T3 Code (`pingdotgg/t3code`)](https://github.com/pingdotgg/t3code)** — 参考 Antigravity 模型枚举映射（如 `1532` / `1533` → `gemini-4-neon`）对齐。

---

## 开源协议

本项目采用 **[CC BY-NC-SA 4.0](LICENSE)**（署名 - 非商业性使用 - 相同方式共享 4.0 国际许可协议）：

- **允许**：个人学习、研究、非商业场景下的使用、修改与同协议分享（需保留署名）。
- **禁止**：任何未经授权的商业使用（含二次打包售卖、收费服务集成等）。
