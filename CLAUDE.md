# Mosaic

A Windows disk space viewer in Rust (`eframe`). Its point is that one person can
read the code and trust it, so prefer less code, few dependencies and no network calls.

## Commands

```powershell
cargo check                     # under a second
cargo test                      # a few seconds
cargo clippy --all-targets -- -D warnings
cargo fmt
cargo build --release           # everyday build, a few seconds
cargo build --profile dist      # slow, only for a copy to publish
```

CI runs the format check, clippy, the tests and a dependency advisory check.
Tests marked `#[ignore]` touch the real PC (Recycle Bin, Defender, your folders).
`recycles_throwaway_files` leaves files in the Recycle Bin.

## Safety rules

- Write a failing test before changing anything that deletes files, or that tells
  people something is safe.
- Recycling goes through `App::delete`, which calls `system::refusal` on every path
  just before acting. `system::protected` alone looks only at the text of a path.
- Permanent deletion happens only in `clean.rs`, only inside the folders listed in
  `targets`, and never through a link or junction.
- After deleting, look at the drive to see what went. Do not trust the return code.
- Security must never look cleaner than it is. Anything skipped, unreadable or cut
  short goes in `Findings::gaps`, which the screen and the report both show.
- Tests delete only inside a `testing::Sandbox`.

## How it fits together

- `scan` builds the tree, `loaded` holds it with its lists and search, `selection`
  picks items by position (`At`). Positions change after any delete or scan.
- `app` owns the state. `list`, `map` and `treemap` draw. `cleanup` and `security`
  are screens over `clean` and `threats`.
- Slow work runs in a `task::Task`, never on the window's thread.
- `testing::Screen` runs the interface without a window and finds controls by their
  screen reader names, so give anything hand-drawn a `widget_info`.

## Out of scope

Windows in languages other than English: Defender's output is matched in English.
