# potato_clock

[中文](README.md) | English

A terminal Pomodoro timer. Choose focus and break durations at startup, then let it loop. During focus or a break, press `n` to jot down a note or question; AI condenses it into points, and breaks show a numbered list. Event logs are appended to monthly JSONL files, while the AI summary and daily statistics persist in a local state file.

## Run

```sh
cargo run --release
```

Startup settings:

- Up/Down or Tab switch fields; Left/Right adjust by 1 minute
- Type digits to enter minutes; Backspace deletes
- Enter starts; q or Ctrl+C quits

During a run:

- Space pauses / resumes
- `n` records a note (supports adding, merging, and deleting existing to-dos); input pauses the timer automatically, Enter saves and resumes, Esc cancels
- `s` opens the "Statistics & Notes" secondary page to view today's and cumulative focus statistics and the persistent AI to-do list; press `S` or `Esc` to return to the timer
- `q` ends the current phase and enters the exit review page (the record is marked incomplete); the review page shows current and today's statistics, Left/Right switch between the AI summary and original notes, Up/Down scroll, and `Q` / `Enter` / `Esc` confirms exit
- While typing, Left/Right move the cursor, Home / End jump to the start / end, Delete removes the character at the cursor; the line scrolls horizontally when the text is wider than the terminal
- A single note is limited to 500 characters
- Pause time accumulates across phases; while paused, a yellow `+mm:ss` timer appears on the right, then counts down and merges into the total when you resume
- A pause counts as one pause only if it lasts at least 30 seconds; shorter pauses still add time. Pauses caused by `n` input count too
- After every 4 focus sessions comes a long break; long break duration = focus + break
- When a phase ends naturally, a full-screen rainbow wave of color blocks sweeps from top-left to bottom-right and then clears to reveal the next screen; a system alert sound plays once (Bottle when focus starts, Blow when a break starts, via `afplay` on macOS, falling back to the terminal bell if playback fails or on other platforms) and a macOS notification is sent
- The setup, timer, break, and exit summary screens are all centered horizontally and vertically in the terminal

During breaks:

- All notes from the current run are shown; they are hidden during focus
- The summary view is a full list maintained and revised by AI, numbered by point; the original view is numbered by input order (first input = 1)
- Every summary item starts with a short label (for example `待办：` "to do" or `待确认：` "to confirm"); items of the same kind reuse the same label, and consecutive related questions are merged into one to-confirm item
- Left/Right switch between original and summary views; the choice persists across later breaks
- Up/Down scroll the list; `r` retries all failed notes in one combined request
- Generating items show a rainbow blinking placeholder; when finished, the full summary replaces the list

## AI configuration

Default path:

```
~/Library/Application Support/potato_clock/config.toml
```

See `config.example.toml` in the repository. Keep `api_key` in the local file and never commit it. You can also use environment variables:

- `POTATO_CLOCK_CONFIG`: path to the configuration file
- `POTATO_CLOCK_API_KEY`: overrides `api_key`

The default is DeepSeek's OpenAI-compatible API:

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

AI only organizes content: it condenses information into short points and turns questions into to-confirm items without answering or expanding them. Each new note is sent together with the current full summary, and AI may rewrite, merge, or remove duplicates before returning the revised full list. A series of related questions becomes a single to-confirm item instead of being split by question marks. Every item must have a short label, and labels of the same kind stay consistent; near-synonyms such as `待确认问题` are normalized to the first established label. If the configuration is missing or a request fails, the item shows an error and can be retried without affecting the timer.

## Records

Default data directory:

```
~/Library/Application Support/potato_clock/
```

Set `POTATO_CLOCK_DATA_DIR` to use another directory. The directory contains:

- `logs/YYYY-MM.jsonl`: event logs archived by the month in which the event occurred, append-only, one JSON object per line, existing lines are never rewritten.
- `state.json`: persistent state holding the full AI-maintained summary list and per-day statistics (completed focus/break counts, focus/break seconds, paused seconds, and pause count). The overview page and exit review page read today's and cumulative statistics from it, and the next run continues revising the saved summary.
- Legacy `sessions.jsonl`: the single-file log used by older versions. New versions no longer append to it; if `state.json` is missing but `sessions.jsonl` exists, startup aggregates daily statistics and the last AI summary from it into `state.json`, keeping the original file.

Focus phases whose actual net focus time is under 5 minutes are not written; breaks are always recorded.

The event log `schema` is currently 2, and each line is identified by `record_type`.

### `phase` record

| Field | Description |
| --- | --- |
| `record_type` | `phase` |
| `id` | Unique id derived from the phase start time, millisecond precision |
| `kind` | `focus` / `short_break` / `long_break` |
| `cycle` | Cycle number, 4 focus sessions per cycle |
| `focus_in_cycle` | Index of the focus within the cycle; a break records the focus it follows |
| `started_at` / `ended_at` | Phase start / end time with timezone |
| `planned_secs` | Planned duration in seconds |
| `actual_secs` | Actual net seconds, excluding pauses |
| `paused_secs` | Pause total for this phase, in seconds |
| `completed` | Whether the phase finished naturally; false if ended early |
| `end_reason` | `finished` or `quit` |
| `settings` | Snapshot of durations and cycle settings for this run |
| `app_version` | Program version at write time |

### `note` record

Written immediately when a note is submitted with `n`.

| Field | Description |
| --- | --- |
| `record_type` | `note` |
| `id` | Record id, unique within the phase |
| `seq` | Input sequence in this run, starting at 1 |
| `text` | Original input |
| `created_at` | Submission time |
| `kind` / `cycle` / `focus_in_cycle` | Phase at submission time |
| `phase_id` | Id of the containing phase, matching the `phase` row |
| `status` | `pending` when written |
| `app_version` | Program version at write time |

### `note_update` summary update

Appended after AI succeeds or fails. On success, `points` is the full revised summary list; on failure it is empty. To read the current summary, take the latest row with `status = done`.

| Field | Description |
| --- | --- |
| `record_type` | `note_update` |
| `id` | Id of the `note` row that triggered this summary; a combined retry writes the same full list for each id |
| `status` | `done` / `failed` |
| `points` | Full summary list; empty on failure |
| `error` | Failure reason; null on success |
| `model` / `reasoning_effort` | Model and reasoning level actually used |
| `updated_at` | Update time |

`note` rows keep every original input, while `note_update` rows keep the global snapshot after each summary. Read `note_update` in time order and the last successful row is the current summary. The original view does not depend on AI and always follows `note.seq`.

## Tests

```sh
cargo test
```
