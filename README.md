# potato_clock

终端番茄钟：启动时设置单次专注与单次休息时长，循环计时，并把每次专注记录追加到本地文件。

## 运行

```sh
cargo run --release
```

启动后进入设置界面：

- 上下键切换字段，左右键调整 1 分钟，Shift + 左右键调整 5 分钟
- 数字键直接输入分钟数，退格删除
- 回车开始，q 退出

运行中：

- 空格 暂停 / 继续
- q 结束当前阶段并退出（记录标记为未完成）
- 每完成 4 次专注进入一次长休息，长休息时长 = 专注时长 + 休息时长
- 阶段自然结束会自动切到下一阶段，并响铃、发送 macOS 通知

## 记录

默认路径：

```
~/Library/Application Support/potato_clock/sessions.jsonl
```

可用环境变量 `POTATO_CLOCK_DATA_DIR` 改到其它目录。文件按行追加，一行一条 JSON，从不改写已有记录。

实际净专注时长不足 5 分钟的专注阶段不会写入；休息阶段不受此限制，照常记录。

字段：

| 字段 | 说明 |
| --- | --- |
| `schema` | 记录格式版本，当前为 1 |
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

## 测试

```sh
cargo test
```
