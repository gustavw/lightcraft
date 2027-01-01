# Linked libraries: what is shown, and what isn't

31 December 2026, on upstream v0.24.0. Apple silicon, macOS 27.

"User" means that the user did it in the test account and judged the result. "Automated" means a test on the stand-in
provider, which says nothing about Apple Photos itself.

## Acceptance criteria (specification, section 11)

| # | Criterion | Shown by | State |
|---|---|---|---|
| 1 | Photos added in Photos appear | User, automated | Met |
| 2 | Albums and folders match, also while running | User, automated | Met |
| 3 | An RW2 is developed from sensor data | User, and the engine refuses a raw it can only show from its embedded preview | Met |
| 4 | An edit is saved to the same asset | User, automated | Met |
| 5 | The original is byte-identical after saving | The trial program in the test account, for a JPEG, a raw and a RAW+JPEG pair | Met |
| 6 | A saved edit reopens after a restart and an emptied cache | User for reopening, automated with a new, empty library | Met |
| 7 | Revert to Original | User from LightCraft, automated | Reverting from Photos has no record of its own |
| 8 | An edit made in Photos in between isn't replaced unasked | User, automated | Met |
| 9 | Ratings, favourites, words, both ways | User, automated | Met |
| 10 | Picks and labels survive a restart, and are shown as local | Automated; the Info panel says it | Met |
| 11 | Similar and blurred photos found, rejected ones deleted after a question | User, automated | Met |
| 12 | Failed, partial and cancelled operations are told | Automated; user for a declined deletion | Met on the stand-in |
| 13 | The cache keeps its limit, and clearing it loses no edits | Automated | Met on the stand-in |
| 14 | The guard refuses outside the test account | Automated. A run in the normal account is not recorded in the documents | Met in the tests |
| 15 | LightCraft's normal library works as before | Upstream's own tests | Met, as far as they reach |
| 16 | Latest release merged, footprint within budget | Counted, below | One file over the limit the user has approved |

The code that calls PhotoKit was split into smaller files, and pictures now come on three threads. The user's results are from
before that. Part P of the test protocol repeats them, and **has not been run yet**. Nor has part Q: edits that are saved without a Save.

## Footprint

It is **39 files and 126 lines** of `.rs` and `.toml` files that upstream has: 118 lines added and 8 taken out. The limit is
37 files and 456 lines, approved by the user on 2026-12-31. The two files above it are `dialogs/settings/performance.rs`, one
line for Clear Fetched Originals, and `engine/src/cmd.rs`, two lines that register our commands from a file of ours. It was 15 files and 150 lines at the start.

| Where | Lines | Why |
|---|---|---|
| `panels/right/info.rs` | 20 | Fields that can't be changed, and where the original is |
| `panels/left/albums.rs` | 11 | Albums that only the provider changes |
| 37 other files | 95 | At most 7 lines each: a module, or one question about the open library |

A hook is a line added, most often one that calls a file of ours. A line of upstream's is changed only where nothing can be
added: a default feature, a list of crates, a field that is to be shown as disabled. When a hook needs more than a call, put what it does in a file of ours. Put it where upstream seldom
adds anything, so not first or last in a list.

## As patches

`tools/upstream-patch.sh` makes what the fork adds into patches: one with the new files, and one for each file of
upstream's that is changed. It takes them from git each time, so there is no copy to keep up to date.

| Command | What it does |
|---|---|
| `make FOLDER` | Writes the patches |
| `apply FOLDER CHECKOUT` | Applies them to a clean checkout, and names each hook that doesn't fit |
| `try REF` | Both, on a temporary checkout that is removed afterwards. `--check` compiles it too, which takes many GB |

Tried on 2026-12-31:

| On | Fit | Merged by git | By hand |
|---|---|---|---|
| `v0.24.0`, which the fork is based on | 41 | 0 | 0 |
| upstream's `main` at `75c9d31d9`, 2258 commits later | 23 | 14 | 4 |

The four are `AGENTS.md`, `docs/background-tasks.md`, `xtask/src/roots.rs` and `panels/notices.rs`. On `main`
the result **has not been compiled**: that a hook fits doesn't show that what it calls is still there.

## Measured

A release build on a stand-in provider with an album for each 200 photos. **PhotoKit is not in these numbers.**

| Case | 20,000 photos | 100,000 photos | Target |
|---|---|---|---|
| First picture in the grid | 0.6 s | 1.8 s (1.4 s another time) | 2 s |
| Everything listed, in the window | 0.6 s | 3.2 s | |
| Longest frame while listing | 42 ms | 46 ms | |
| Next photo in the loupe, its picture made already | 79 ms at most, half within 37 ms | 81 ms at most, half within 40 ms | 100 ms |
| A rating, with the frame that shows it | 14 ms | 34 ms | |
| 100 captions sent and read back | 0.5 s | 0.5 s | |
| Open again | 0.13 s | 0.65 s | |

Before Phase 6, 100,000 photos took 4.8 s to list in the engine alone, and now take 1.9 s. Taking over what 100
originals say went from 2.2 s to under 1 ms. 100 captions went from 3.6 s to 0.5 s. **Scrolling was not measured.**

Run them again with `--release --ignored`: `linked::tests::measure` in the engine, and
`a_large_library_in_the_window` in `ui-egui`. `PHOTOS` sets how many.

### With Apple Photos

The user ran the viewer on their own library of about 19,000 photos and videos, with iCloud Photos, on 1 January 2027.

| Case | Result |
|---|---|
| Everything listed | Within two and a half minutes |
| Disk space for the list | About 86 MB |
| Pictures of 1,440 pixels for a grid of the whole library | 4.4 a second, 0.65 MB each. It would have taken over an hour, and the limit of 2 GB would have been reached at about 3,000 |
| Deleting a photo | Refused |

With small pictures for the grid, the same day: 6 to 12 ms for a picture, and 84 ms in one period of the log. Nothing failed
and nothing queued. The user found it slow all the same. What was not on screen, or one screen away, was not loaded, so
every scroll met empty cells. Thumbnails of the whole library are made in the background since then, and the log says how
long cells on screen wait.

The user ran that build on the same library, still on 1 January 2027:

| Case | Result |
|---|---|
| Thumbnails made in the background | 11,875 in the first 30 seconds, and 17,689 within five and a half minutes of starting the app |
| Time for each | 7 to 8 ms on average |
| Disk space for all thumbnails | 615 MB |
| Skipped, because the computer has no picture that is good enough | 4,874. They are made when they are scrolled to |
| Failed | 2 |
| Changes asked of Photos, by the receipts | None |

Only 13 cells had to wait for a thumbnail on screen in that run: half within 24 ms, and the slowest 67 ms. **That is too few
to say how scrolling through the photos that are only in iCloud feels.**

## What was changed at the provider, and how it goes

- `linked-receipts.jsonl` in the library's folder has a line before each change and one with the answer, by the provider's
  identifiers. Without the first line nothing is asked. `linkedLibrary.status` sums up what was asked since the library
  was opened, as `receipts`.
- The log of the app has how long listing took, how many pictures were made and how long each took, and what the receipts
  say when the library is closed.

## Not shown

- **Windows, Linux and the web build** with these changes.
- **A screen reader** on what is new.
- **Writing to a person's own library.** The live build can, for at most 20 photos in one album. The user
  saved, reverted and saved an edit with it on 1 January 2027, and Photos showed each. The controls stood at their defaults
  when the photo was shown again, until one was moved. They have the saved settings at once since then; **that has not been
  tried with Photos yet**, and nor have ratings, captions, keywords, dates and places.

## Known limits

- Live Photos show their still picture only.
- Videos are left out. An album that holds only videos is shown empty.
- Export, merging and Denoise are refused in a linked library.
- Moving or ordering albums and smart albums is refused.
- The command line and MCP can't open Apple Photos.
- Camera, lens and exposure are empty until the original has been fetched.
- Capture times are shown in the time zone of this Mac.

## Build

| What | How |
|---|---|
| Ordinary build | `cargo build --release -p lightcraft`. It can't open Apple Photos: the guard refuses |
| Test build | `tools/photos-test-app.sh FOLDER lightcraft`, for the test account |
| Trial program | `tools/photos-test-app.sh FOLDER` |
| Viewer, which can't change anything | `tools/photos-test-app.sh FOLDER viewer`, in the account it is for |
| Live, which can change up to 20 photos in the album `LightCraft Live` | `tools/photos-test-app.sh FOLDER live`, in the account it is for |

The script starts none of them, and neither should an agent. `FOLDER` has to exist.

## Take in a new upstream release

1. `git fetch upstream release`, and `tools/upstream-patch.sh try upstream/release` to see what will not fit. Then
   `git merge upstream/release`. Merge, don't rebase.
2. `cargo xtask model` and `cargo xtask layers`: do the parts still fit together?
3. `cargo test -p lightcraft-provider -p lightcraft-photokit`, `cargo test -p lightcraft-engine linked`, and
   `cargo test -p lightcraft-ui-egui linked_library`.
4. `cargo xtask ci --quick`.
5. Count the footprint again and correct it above:
   `git diff --numstat $(git merge-base HEAD upstream/release) -- '*.rs' '*.toml'`, leaving out files that upstream lacks.
6. Build the test build, and go through parts A, B and P of the test protocol in the test account.

New commands from upstream are refused in a linked library until `policy.rs` lists them. That is on purpose.
