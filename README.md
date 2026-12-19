# potato_clock

[![CI](https://github.com/pyqppp/potato_clock/actions/workflows/ci.yml/badge.svg)](https://github.com/pyqppp/potato_clock/actions/workflows/ci.yml)
[![Rust](https://img.shields.io/badge/rust-edition%202024-orange)](https://www.rust-lang.org/)
[![License: MIT](https://img.shields.io/badge/license-MIT-green.svg)](LICENSE)
[![Platform](https://img.shields.io/badge/platform-macOS-lightgrey.svg)](#环境要求)

中文 | [English](README_EN.md)

终端番茄钟：启动时设置单次专注与单次休息时长，循环计时；专注或休息时可以按 `n` 记下信息或问题，AI 会把内容整理成要点，休息阶段按编号列表展示。事件日志按月份追加写入本地 JSONL，AI 总结与每日统计持久化在本地状态文件中。

## 功能特性

- 启动时自定义专注与休息时长，每完成 4 次专注自动进入一次长休息
- 专注与休息期间均可记录随记，AI 将随记合并修订为带标注的待办/待确认列表
- 休息阶段在 AI 提炼与原始随记之间切换，支持失败条目合并重试
- 暂停计时与暂停统计；输入随记时自动暂停计时
- 统计与随记总览页，查看今日/累计专注统计与持久化的 AI 待办列表
- 退出复盘页，退出前查看本次与今日统计以及 AI 提炼/原始随记
- 阶段切换时播放全屏彩虹波浪色块动画、系统提示音并发送 macOS 通知
- 设置、计时、休息、统计与复盘界面均在终端内居中显示
- 本地持久化：按月 JSONL 事件日志与 `state.json` 状态文件，兼容旧版日志迁移

## 环境要求

- Rust stable（edition 2024，需要 Rust 1.85 或更高版本）
- 支持真彩色（24-bit）的终端
- 提示音与通知：macOS 上使用系统提示音（`afplay`）与系统通知（`osascript`）；其他平台或播放失败时回退到终端响铃，且不发送 macOS 通知

## 安装

从源码构建：

```sh
git clone https://github.com/pyqppp/potato_clock.git
cd potato_clock
cargo build --release
./target/release/potato_clock
```

也可以直接运行：

```sh
cargo run --release
```

或安装到 Cargo 的 bin 目录：

```sh
cargo install --path .
```

## 使用

### 设置界面

- 上下键 / Tab 切换字段，左右键调整 1 分钟
- 数字键直接输入分钟数，退格删除
- 回车开始，`q` 或 `Ctrl+C` 退出

### 运行中

- 空格 暂停 / 继续
- `n` 记录一条随记（支持新增、合并与删除已有待办）；输入时自动暂停计时，回车保存并恢复，Esc 取消
- `s` 打开「统计与随记总览」二级页面，查看今日与累计专注统计以及持久化的 AI 待办列表，按 `S` 或 `Esc` 返回计时
- `q` 结束当前阶段并进入**退出复盘页**（记录标记为未完成）
- 输入中左右键移动光标，Home / End 跳到首尾，Delete 删除光标处字符；内容超宽时横向滚动
- 单条记录最多 500 字
- 暂停累计跨阶段叠加；暂停时右侧黄色 `+mm:ss` 实时计时，恢复后倒计时并入累计
- 单次暂停满 30 秒计 1 次，不足 30 秒只累计时长；`n` 输入造成的暂停同样计次
- 每完成 4 次专注进入一次长休息，长休息时长 = 专注时长 + 休息时长
- 阶段自然结束会自动切到下一阶段：全屏彩虹波浪色块动画从左上到右下覆盖再退场露出新界面；同时播放一次系统提示音（专注开始播 Bottle，休息开始播 Blow，macOS 上通过 `afplay` 调用，失败或其他平台回退终端响铃）并发送 macOS 通知
- 设置、计时、休息与退出复盘界面都在终端内水平、垂直居中

### 休息阶段

- 展示本次运行记下的所有条目；专注阶段隐藏
- 总结视图是 AI 合并修订后的完整列表，每个要点编号；原文视图按输入顺序编号（第 1 次输入为 1）
- 每条总结带一个简短标注（如“待办：”“待确认：”），同类条目复用同一个标注；连续相关的问题会合并为一个待确认项
- 左右键切换原文 / 总结视图，选择会保持到后续休息
- 上下键滚动列表；所有失败项按 `r` 合并成一次重试
- 生成中的条目显示彩虹闪烁占位，完成后用新的完整总结替换列表

### 统计与随记总览

运行中按 `s` 打开，展示今日/累计的完成轮数、专注时长与暂停次数，以及持久化的 AI 提炼/原始随记列表。

- 左右键切换 AI 提炼 / 原始随记
- 上下键滚动列表
- `S` 或 `Esc` 返回计时
- `q` 结束当前阶段并进入退出复盘页

### 退出复盘页

运行中按 `q` 会结束当前阶段并进入退出复盘页，同时展示本次与今日统计以及 AI 提炼/原始随记列表。

- 左右键切换 AI 提炼 / 原始随记
- 上下键滚动列表
- `Q` / `Enter` / `Esc` 确认退出

## AI 配置

默认读取：

```
~/Library/Application Support/potato_clock/config.toml
```

可参考仓库里的 `config.example.toml`。`api_key` 只写在本地文件，不要提交到仓库。也可用环境变量：

- `POTATO_CLOCK_CONFIG`：指定配置文件路径
- `POTATO_CLOCK_API_KEY`：覆盖配置文件里的 api_key

默认使用 DeepSeek 的 OpenAI 兼容接口：

```toml
[ai]
base_url = "https://api.deepseek.com/v1"
api_key = "sk-..."
model = "deepseek-flash"
reasoning_effort = "high"
timeout_secs = 30
max_tokens = 4000
temperature = 0.2
```

AI 只做整理：信息压缩成简短要点，问题只提炼为待确认事项，不回答问题、不扩写。每次新记录都会连同当前完整总结一起发给 AI，AI 可以修改、合并、删除重复项，并返回更新后的完整列表。连续相关的一串疑问会合并成一个待确认项，而不是按问号机械拆分。每条都必须带简短标注，同类条目标注保持一致；程序会把“待确认问题→待确认”这类近义写法归并到首次出现的标注。配置缺失或请求失败时，条目会显示错误并可重试，不影响计时。

## 记录

默认数据目录：

```
~/Library/Application Support/potato_clock/
```

可用环境变量 `POTATO_CLOCK_DATA_DIR` 改到其它目录。目录中包含：

- `logs/YYYY-MM.jsonl`：按事件发生月份归档的事件日志，按行追加，一行一条 JSON，从不改写已有记录。
- `state.json`：持久化状态，保存 AI 维护的完整总结列表以及按天统计（完成专注/休息轮数、专注/休息秒数、暂停秒数与暂停次数）。总览页和退出复盘页使用其中的今日与累计统计，下次启动时也会带着已保存的总结继续整理。
- 旧版 `sessions.jsonl`：旧版本使用的单文件日志。新版本不再向它追加；当 `state.json` 不存在但存在 `sessions.jsonl` 时，启动会自动从中汇总每日统计和最后的 AI 总结并写入 `state.json`，原文件保留。

实际净专注时长不足 5 分钟的专注阶段不会写入；休息阶段不受此限制，照常记录。

### `state.json`

`state.json` 的 `version` 当前为 1，主要字段：

| 字段 | 说明 |
| --- | --- |
| `version` | 状态文件版本，当前为 1 |
| `summary` | AI 维护的完整总结列表 |
| `daily` | 按 `YYYY-MM-DD` 索引的每日统计，包含 `focus_completed`、`break_completed`、`focus_secs`、`break_secs`、`paused_secs`、`pause_count` |

### 事件日志

事件日志的 `schema` 当前为 2，每行用 `record_type` 区分：

#### `phase` 阶段记录

| 字段 | 说明 |
| --- | --- |
| `record_type` | `phase` |
| `id` | 由阶段开始时间生成的唯一 id，精确到毫秒 |
| `kind` | `focus` / `short_break` / `long_break` |
| `cycle` | 第几轮，每轮 4 次专注 |
| `focus_in_cycle` | 本轮内的第几次专注；休息阶段记录其前面那次专注的序号 |
| `started_at` / `ended_at` | 阶段开始、结束时间（带时区） |
| `planned_secs` | 计划时长（秒） |
| `actual_secs` | 实际净时长（秒），不含暂停 |
| `paused_secs` | 暂停累计（秒） |
| `completed` | 是否自然完成；提前结束为 false |
| `end_reason` | `finished` 或 `quit` |
| `settings` | 本次运行使用的时长与循环配置快照 |
| `app_version` | 写入时的程序版本 |

#### `note` 原文记录

按 `n` 提交时立即写入。

| 字段 | 说明 |
| --- | --- |
| `record_type` | `note` |
| `id` | 记录 id，阶段内唯一 |
| `seq` | 本次运行的输入序号，从 1 开始 |
| `text` | 输入原文 |
| `created_at` | 提交时间 |
| `kind` / `cycle` / `focus_in_cycle` | 提交时所处阶段 |
| `phase_id` | 所属阶段的 id，与 `phase` 行对应 |
| `status` | 写入时为 `pending` |
| `app_version` | 写入时的程序版本 |

#### `note_update` 总结更新

AI 返回或失败后追加。成功时 `points` 是合并修订后的完整总结列表，失败时为空；读取时取最新一条 `status = done` 的记录作为当前总结。

| 字段 | 说明 |
| --- | --- |
| `record_type` | `note_update` |
| `id` | 触发这次总结的 `note` 行 id；合并重试时多个 id 会写入相同的完整列表 |
| `status` | `done` / `failed` |
| `points` | 完整总结列表，失败时为空 |
| `error` | 失败原因，成功时为 null |
| `model` / `reasoning_effort` | 实际使用的模型与推理档位 |
| `updated_at` | 更新时间 |

`note` 行保存每次输入的原文，`note_update` 行保存该次总结后的全局快照。按时间顺序读取 `note_update`，最后一条成功记录就是当前总结；原文视图不依赖 AI，始终按 `note.seq` 展示。

## 开发

```sh
cargo fmt --all -- --check
cargo clippy --all-targets -- -D warnings
cargo test --all-targets
```

仓库通过 GitHub Actions 在 Ubuntu 与 macOS 上运行以上检查。

## 许可证

本项目使用 MIT 许可证，详见 [LICENSE](LICENSE)。
