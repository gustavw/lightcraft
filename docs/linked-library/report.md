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
| 16 | Latest release merged, footprint within budget | Counted, below | **Not met**: the footprint is over |

The code that calls PhotoKit was split into smaller files, and pictures now come on three threads. The user's results are from
before that. Part P of the test protocol repeats them, and **has not been run yet**.

## Footprint

The limit is 15 existing source files and 150 lines. It is **37 files and 456 lines**, counted as lines added and removed in
`.rs` and `.toml` files that upstream has. The user was last told 19 files, after Phase 2.

| Where | Lines | Why |
|---|---|---|
| `panels/right/info.rs` | 67 | Fields that can't be changed, and where the original is |
| `cmd/similar.rs`, `find_similar.rs` | 118 | Finding duplicates shares the search for similar photos |
| 34 other files | 271 | A menu entry, a module, or one question about the open library |

A merge meets a conflict only where upstream changes the same lines. To get under the limit, features would have to go.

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

## Not shown

- **iCloud Photos and shared albums.** The test account has neither. That is what the viewer is for, and it has never been started.
- **A large library in Apple Photos.** The test library has 33 items.
- **Windows, Linux and the web build** with these changes.
- **A screen reader** on what is new.
- **Writing to a person's own library.** No build can do it.

## Known limits

- Live Photos show their still picture only.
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

The script starts none of them, and neither should an agent. `FOLDER` has to exist.

## Take in a new upstream release

1. `git fetch upstream release && git merge upstream/release`. Merge, don't rebase.
2. `cargo xtask model` and `cargo xtask layers`: do the parts still fit together?
3. `cargo test -p lightcraft-provider -p lightcraft-photokit`, `cargo test -p lightcraft-engine linked`, and
   `cargo test -p lightcraft-ui-egui linked_library`.
4. `cargo xtask ci --quick`.
5. Count the footprint again and correct it above:
   `git diff --numstat $(git merge-base HEAD upstream/release) -- '*.rs' '*.toml'`, leaving out files that upstream lacks.
6. Build the test build, and go through parts A, B and P of the test protocol in the test account.

New commands from upstream are refused in a linked library until `policy.rs` lists them. That is on purpose.
