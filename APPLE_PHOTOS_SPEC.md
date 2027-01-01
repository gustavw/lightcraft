# Apple Photos Integration for LightCraft: Development Specification

- **Status:** draft 4, 2026-12-31. All phases are built. What is shown and what isn't: [report](docs/linked-library/report.md).
- **Branch:** `apple_photos`
- **Design:** [docs/linked-library/](docs/linked-library/README.md) has the drawings and the rules. The reasons are in
  [docs/apple-photos-integration.md](docs/apple-photos-integration.md) and
  [docs/photo-provider-design.md](docs/photo-provider-design.md)
- **Next step:** the user has tried the build of Phase 6 in the test account, and the viewer (3.6) on their own library with
  iCloud Photos. The live build (3.7) is the next to try, and only the user starts it.
  Live Photos are left for later.

MUST, SHOULD and MAY are used as in RFC 2119. `AGENTS.md` applies to all work. Section 3 takes precedence over every
functional requirement.

## 1. Objective

Let a user browse, cull, organize and develop the photos in their Apple Photos library directly from LightCraft, with no
manual export or import and no second master library.

- Apple Photos is the system of record for originals, albums, supported metadata and saved edits.
- LightCraft is the interface for culling and raw development.
- The integration stays cheap to keep up to date with upstream LightCraft (section 5).

### 1.1 First usable version

Browse, develop a raw, save the edit back to the same asset, reopen the edit, revert to the original. Everything else
builds on that loop.

### 1.2 Out of scope

- Any iCloud sync engine of our own, and live iCloud testing.
- Reading or writing `Photos.sqlite`, or any file inside a `.photoslibrary` package.
- Libraries other than the System Photo Library (PhotoKit opens no other).
- Creating or editing smart albums and shared albums.
- Emptying Recently Deleted, and any unattended deletion.
- Video. Videos are left out, because LightCraft can't play them. They stay in Apple Photos. (Decided 2027-01-01; they were listed before.)
- Changing anything in a production library during this assignment.

## 2. Platform

- The integration requires **macOS 27 or later** on Apple Silicon. This is checked at runtime.
- LightCraft itself keeps its current minimum macOS version. On older macOS and on other platforms the feature is
  hidden in the UI, and commands refuse with a clear message.
- PhotoKit is the only data source.

macOS 27 is required because it adds the PhotoKit support that otherwise needs the private database:

| Capability | API | Since |
|---|---|---|
| Star rating, read and write | `PHAsset.rating`, `PHAssetChangeRequest.rating` | 27.0 |
| Caption, read and write | `PHAssetExtendedMetadata.caption`, `PHAssetChangeRequest.caption` | 27.0 |
| Keywords, read and write | `PHAssetExtendedMetadata.keywords`, `addKeyword:`, `removeKeyword:` | 27.0 |
| Original file name | `PHAssetExtendedMetadata.originalFilename` | 27.0 |
| Choose raw or JPEG as the original of a pair | `PHOriginalResourceChoice` | 27.0 |
| Changes since a saved token | `fetchPersistentChangesSinceToken:` | 13.0 |
| Capture time zone | `PHAssetExtendedMetadata.timeZone` | 27.3 (optional) |

Source: the Photos framework headers in the Xcode 27.3 SDK. Their runtime behaviour is not verified yet.

`objc2-photos` 0.3.2 lacks at least `PHAssetExtendedMetadata`, according to the reference branch. Missing calls are sent
by selector from the PhotoKit crate, after checking that the object responds to them.

## 3. Data protection and test isolation

### 3.0 Principles

Decided by the user on 31 December 2026. They hold for test builds and for a release.

1. **Never do to a library what can't be put right.** This comes before every feature.
2. **Reach Photos through PhotoKit only.** Nothing reads or writes the Photos database or a file inside the library package,
   and no script drives Photos. PhotoKit keeps the library sound, the originals unchanged, and asks before a deletion.
3. **PhotoKit is not a backup.** It carries out what it is asked to: a rating, caption, keyword, date or place that is
   replaced is gone at the provider. Undo brings it back only while LightCraft runs, so LightCraft
   keeps the replaced values and can put them back later. A deleted album is not in Recently Deleted.
   With iCloud Photos, every change reaches the person's other devices. So what can't be recovered in Photos MUST be asked about or be possible to undo, a change to many photos MUST show how many, and a new kind of change MUST be
   tried in the test library first.

### 3.1 Absolute rules

During development and testing, neither the agent nor any build or test may:

- read, query, modify or delete anything in the user's own Photos library or iCloud Photos;
- fall back to the user's library when the test environment is missing;
- change the user's System Photo Library or iCloud settings;
- request or use Apple Account credentials;
- bypass macOS privacy controls;
- overwrite an existing LightCraft installation, catalog or configuration.

If isolation cannot be verified, the operation stops before any PhotoKit call.

### 3.2 Test environment

- A separate macOS user account, created by the user, not signed in to any Apple Account.
- A disposable library named `LightCraft Integration Test Library`, set as that account's System Photo Library.
- iCloud Photos off.
- A test build with its own name, bundle identifier, data folder and cache folder.

The agent runs in the user's normal account. It MUST NOT launch anything there that can reach PhotoKit. A plain binary
started from Terminal can inherit Terminal's Photos permission, so this includes `cargo run`, the CLI and tests.
Real PhotoKit tests run only inside the test account, started by the user or by an agent session in that account.

An ad-hoc signed build may be asked for Photos permission again after each rebuild. Phase 1 SHOULD evaluate a stable
self-signed certificate. Creating one needs the user's approval.

### 3.3 Safety guard

PhotoKit offers no public way that we have found to identify the open library or to tell whether iCloud Photos is on.
The guard therefore uses the checks below, in this order. Every check fails closed.

| # | Check | When | Touches PhotoKit |
|---|---|---|---|
| 1 | The build is the test build (bundle identifier) | At start | No |
| 2 | The current macOS account is the approved test account, by user ID and name | Before the first PhotoKit call | No |
| 3 | A setup file in that account holds the user's dated confirmation that no Apple Account is signed in and iCloud Photos is off | Before the first PhotoKit call | No |
| 4 | The library contains the marker album, whose name holds a random ID recorded at setup | After authorization, before any other read | Yes |
| 5 | The asset count is within the limit recorded at setup | With check 4 | Yes |
| 6 | Each target asset is on the recorded list of test assets | Before every write, edit or delete | Yes |

- Checks 2 to 6 are repeated before every write.
- Checks 1 to 3 MUST pass before check 4, because check 4 itself reads the library.
- Assets that a test creates are added to the list in check 6 by that test.
- The guard lives in the PhotoKit crate, below every caller, so no UI, CLI or automation path can skip it.
- Setup, which creates the marker album and the asset list, requires checks 1 to 3 and an empty library.
- iCloud being off is **confirmed by the user, not detected**. Reports MUST say so.
- Builds without the guard need separate approval. The viewer (3.6) is the only one.

### 3.4 Test dataset

20 to 50 disposable photos: JPEG, HEIC, DNG, Panasonic RW2 (including DC-S1RM2), RAW+JPEG pairs, exact duplicates,
similar photos, sharp and blurred photos, different dates, GPS and other metadata, edited and unedited photos, favourites,
albums and nested folders.

`tools/apple_photos_testset.py` downloads, derives and verifies the files. Favourites, albums and edits are made in the
test library itself.

Assets MUST be our own, synthetic, public domain, or explicitly provided for this purpose. Provenance is recorded. None
may come from the user's library.

### 3.5 Simulated iCloud states

A stand-in library covers cloud-only assets, download progress, failed and interrupted downloads, offline use, external
changes and conflicting edits. Live iCloud behaviour is always reported as **unverified**.

### 3.6 Viewer for the user's own library

The user wants to try shared albums and iCloud with their own library (31 December 2026). For that there is a second build,
which MUST NOT be able to change the library:

- It offers no editing and no change of any kind, in the PhotoKit crate and not only in the window.
- It has its own bundle identifier, and its own folder for settings and libraries.
- It opens no other library and no files on disk, and ends at once when it is started without its own folder.
- **Only the user starts it.** Section 3.1 still holds for the agent, for tests and for every other build.

### 3.7 Live build: a few photos in the user's own library

Decided by the user on 1 January 2027. A backup of their own was first a condition. The user has chosen to do without one
and relies on iCloud Photos and on PhotoKit. iCloud Photos is not a backup: it carries every change to all devices (3.0).
The build therefore has narrow limits, in the PhotoKit crate and not only in the window:

- It MUST change only photos that are in the one album named `LightCraft Live`, which the user makes and fills in Photos.
  With no such album, two of them, or more than 20 photos in it, nothing is changed.
- It MUST NOT delete anything, and MUST NOT make, change or fill albums.
- All of this is checked again right before every change.
- It has its own bundle identifier and folders, as the viewer has, and opens no other library and no files on disk.
- **Only the user starts it.** Section 3.1 still holds for the agent, for tests and for every other build.
- The user is advised to fill the album with duplicates (Image > Duplicate 1 Photo in Photos).
- Wider limits are a new decision of the user's.

## 4. Starting point

### 4.1 Already in LightCraft

- Compare and Survey views, synchronized zoom, auto-advance, ratings, flags, labels.
- Assisted culling: focus score, clipping, and grouping of look-alike shots taken close together (10 s by default).
- Raw development, masks, presets, copy and paste of settings, batch edits.
- Panasonic RW2 decoding from sensor data, with DC-S1RM2 listed as verified upstream.
- Export to Apple Photos through Apple Events (`docs/apple-photos.md`). This stays unchanged.

### 4.2 Reference branch

`feat/apple-photos-metadata` in `vmax77/lightcraft`: 54 commits, 110 files, about 11,000 added lines. A trial merge into
`apple_photos` conflicted in 26 files. It MUST NOT be merged wholesale.

| Part | Decision |
|---|---|
| `crates/photokit`: safe wrapper, authorization, downloads, save edit, read adjustment data | Port and extend |
| `photos_save`, `photos_restore`: save edits and read them back | Adapt |
| `photos_sync`: detect edits made elsewhere | Adapt the logic |
| `apple_photos_library`: `Photos.sqlite` reader | Do not use |
| `photos_browse`: browsing on top of that reader | Rewrite on PhotoKit |
| `photos_edit`: permanent copy of the original when editing | Replace with the bounded cache |
| New `Source` variant and catalog operation | Replace with a separate store (section 5) |

Ported code keeps its attribution. Its manual test results are claims until repeated in our test environment.

### 4.3 Related upstream work

- Issue #1622 (this feature) is labelled `needs decision`. Issue #6423 asks for in-place editing from Photos.
- PR #7368 adds copies of LightCraft photos to Apple Photos, with its own PhotoKit crate.

Check their status again at the start of each phase. If upstream accepts a PhotoKit crate, move to it.

## 5. Staying up to date with upstream

This is a design requirement, equal in weight to the functional ones.

### 5.1 Code rules

1. New code lives in new files: the `provider` and `photokit` crates, `engine::linked` and `ui-egui`'s `linked_library`.
2. Existing files get only small hooks, such as a module declaration, a command registration or one call. A hook asks
   about the open library or a photo, and names no provider.
3. Budget: at most **37 existing source files** changed and **456 lines** changed in them, excluding `Cargo.lock`. The user
   approved this on 2026-12-31; it was 15 files and 150 lines at first.
   Exceeding it needs a stated reason and the user's approval. It is now 39 files and 126 lines
   ([report](docs/linked-library/report.md)). `tools/upstream-patch.sh` makes them into patches.
4. The catalog format and its version number MUST NOT change. Upstream numbers versions in sequence, so a private
   number could collide and make catalogs unreadable.
5. No new `Source` variant. It would touch many files and be written into catalogs.
6. Data about a linked library goes in a separate, versioned file in that library's folder (`linked.json`).
7. Integration documentation goes in its own files. Do not edit `docs/parity-checklist.md` or `docs/whats-new.md` until
   work is prepared for upstream.
8. Do not refactor, reformat or rename upstream code on this branch.

### 5.2 Branch workflow

Remotes: `origin` is the fork `gustavw/lightcraft`, `upstream` is `storytold/lightcraft`, and `vmax77` holds the
reference branch (section 4.2).

- Feature work happens only on `apple_photos`. The fork's `main` holds no work of its own.
- The base is upstream's `release` branch. After each upstream release:
  `git fetch upstream release && git merge upstream/release`. Merge, do not rebase.
- `git rerere` is enabled so repeated conflicts are resolved the same way.
- After each merge, run `cargo xtask ci --quick`, the Apple Photos tests and the footprint check from rule 3.
- An upstream pull request is prepared on its own branch from upstream `main`, small and independent.

### 5.3 HEIC

Apple Photos libraries are largely HEIC, so this fork turns the `heif` feature on by default in `apps/lightcraft` and
`apps/lightcraft-cli` (one line each). Upstream leaves it off because HEVC patents are the distributor's decision.
Review that before distributing builds to others, and do not include this change in upstream pull requests.

## 6. Architecture

```text
lightcraft   registers the providers              (one line in the desktop app)
ui-egui      linked libraries in the window       (new files, small hooks)
engine       linked: browse, cache, save, sync    (new modules, all actions are commands)
provider     the interface, plain data            (new crate) ── stand-in provider for tests
photokit     Apple Photos as a provider, guard    (new crate, macOS only, used only by the app)
PhotoKit     System Photo Library ── iCloud Photos (handled by Apple)
```

- **General interface:** Apple Photos is one *provider* of a *linked library*. The engine and the window never name it, and
  `cargo xtask layers` fails if they depend on `photokit`. A rule, limit or word that is Apple's belongs in `photokit`.
- **Abilities differ:** a provider says what it can do. Saving edits, and later ratings, albums and deletion, are each
  optional. What the open provider can't do is hidden or refused with a reason, never silently skipped.
- **Text:** the window shows the provider's own name where a requirement below says Apple Photos.
- **PhotoKit crate:** the only new place with `unsafe`. Every block has a `// SAFETY:` comment. It exposes plain data and
  safe functions. Adding it to the `unsafe` list in `AGENTS.md` is a deviation on this fork until upstream accepts it.
- **`Provider` and `PhotoLibrary` traits:** everything above uses only these, so all logic is tested on a stand-in provider
  with another name, without Apple Photos.
- **Commands:** every action is an engine command. Where the CLI or MCP cannot reach PhotoKit, they say why.
- **Identity:** an asset is identified by its PhotoKit `localIdentifier`, never by a path. It is only known to be valid
  on this Mac. `PHCloudIdentifier` is a possible later addition.
- **Metadata ownership:** the provider wins for everything it stores. LightCraft stores only what the provider cannot.
- **Threads:** PhotoKit calls, downloads and renders never block the UI. Long work uses the activity stack.

### 6.1 Questions Phase 0 must answer

The design document answers 1 and 2: a separate companion library that holds records only. 3 to 5 need live tests.

1. How are assets with no local file shown in the grid without a new `Source` variant or persistent catalog records?
2. How can culling, ratings and develop settings work on such photos without entering LightCraft's own catalog?
3. How much adjustment data does PhotoKit accept, and do settings with large masks fit?
4. Does requesting the raw original of a RAW+JPEG pair, and saving an edit on it, work as documented?
5. When does macOS ask the user to confirm an edit or deletion, and does one batch give one prompt?

If question 1 or 2 has no solution within the section 5 budget, present the alternatives instead of exceeding it.

## 7. Functional requirements

These are written for Apple Photos, the first provider. The logic is built in the general layers (section 6), and only what
talks to PhotoKit in `photokit`.

### FR-01 Library access

- Browse all photos, favourites, albums and nested folders directly from PhotoKit.
- Show thumbnails, previews and metadata.
- Load lazily and in pages. Never import the whole library.
- Handle full, limited, denied and restricted access, each with a clear explanation.
- Mark cloud-only assets, and fetch their originals only when needed.

### FR-02 Developing and saving

- Develop from the original resource. For RAW+JPEG pairs, use the raw and show which one is used.
- All existing LightCraft development tools work, including presets and copied settings.
- Save to the same asset: a full-size render plus versioned LightCraft settings. The general layers make both, and
  `photokit` hands them over as `PHContentEditingOutput` and `PHAdjustmentData`. No new asset is created, and the original resource is not changed.
- Saving is always an explicit user action.
- Reopening an asset restores the LightCraft settings from its adjustment data.
- Revert to Original works from LightCraft and from Photos.
- If settings are too large for the adjustment data, refuse to save and say why. Never drop settings silently.
- Adjustment data from a newer or unknown version is left untouched and reported.

### FR-03 Conflicts

- Check the asset's edit state immediately before saving. The provider gives each state an opaque revision, and is told
  which one the save builds on; it refuses when that is no longer the current one.
- If another app has edited it since LightCraft last read it, stop and let the user choose: keep the external edit,
  replace it, or cancel. Never replace it silently.
- Treat Photos as the truth. Do not rely on a cached "has a LightCraft edit" state, because reverts made in Photos have
  been observed to reach PhotoKit late.

### FR-04 Ratings and classification

| Classification | Stored in |
|---|---|
| Stars 0 to 5, favourite, caption, keywords | Apple Photos |
| Pick, reject, colour label | LightCraft only, keyed by asset identifier |

- The UI shows which classifications are local to LightCraft. Do not claim that they sync between devices.
- Favourite and star rating are independent. Neither changes the other.
- Filter and sort by date, name, rating, flag, camera and other available metadata.

### FR-05 Albums and folders

- Create, rename and delete regular albums and folders. Add and remove photos.
- Deleting an album never deletes its photos. The confirmation says so.
- Smart and shared albums are read-only where PhotoKit exposes them, and marked as such.

### FR-06 Deletion

- Delete selected photos with PhotoKit, so they go to Recently Deleted in Photos.
- Always show the number of photos and require explicit confirmation, in addition to any macOS prompt.
- Keep "Delete from Apple Photos" clearly separate from "Remove from album".
- Rejected photos can be reviewed and then deleted as a batch. A recommendation alone never deletes or rejects a photo.
- Automation clients cannot skip the confirmation.

### FR-07 Culling

- Existing Compare, Survey, synchronized zoom, keyboard and auto-advance features work on Apple Photos assets.
- Existing focus, clipping and burst analysis works on them. All results are advisory.
- New: find similar photos beyond short bursts, and likely duplicates across a chosen selection or album.
- Analysis that needs originals from iCloud shows the number and size, when known, and asks before downloading.

### FR-08 Batch operations

- Ratings, flags, keywords, album changes, presets, copied settings and saving edits work on a selection.
- Show progress, and allow cancellation where possible.
- Report each failed photo. A failure does not affect the others.

### FR-09 Cache

- Originals are cached only when needed, in a cache with a size limit the user can change.
- Entries are keyed by asset identifier and modification state, and dropped when the asset changes.
- Files in use or with unsaved edits are never evicted. Unsaved settings survive a cleared cache and a crash.
- Show usage and offer a clear action. Clearing never touches Apple Photos or saved edits.
- Remove abandoned temporary files at start, only inside LightCraft's own cache folder.

### FR-10 Changes made elsewhere

- Observe the library while running, and use the persistent change token to catch up at start.
- Update only the affected assets and albums. If the token has expired, do a full refresh.
- Handle an open photo being changed or deleted elsewhere without losing unsaved settings.

## 8. Quality requirements

### 8.1 Performance

These are targets, not measurements:

| Case | Target |
|---|---|
| First grid content, library of 100,000 assets | under 2 s |
| Scrolling the grid | no visible stalls |
| Next photo while culling, preview available locally | under 100 ms |
| UI blocked by PhotoKit, download or render | never |

Large libraries are measured with the stand-in library, which does not measure PhotoKit itself. Reports MUST state this.
Rendering a 45 MP raw at 100 % takes about 5 s upstream today. Improving that is out of scope.

### 8.2 Integrity

- Read the asset back after each save, and report success only when the new edit is confirmed.
- An interrupted operation leaves either the old or the new state, and is reported.
- A timeout is reported as unknown, never as success or failure.

### 8.3 Privacy

- No telemetry, and no photos or metadata sent to any service.
- Ask for Photos permission only when the user first opens the feature.
- No photo names, captions, locations or keywords in logs.

### 8.4 Tests

- Unit and integration tests use the stand-in provider and run in the normal checks.
- Tests cover the guard, permissions, conflicts, partial failures, cache eviction, interrupted work and deletion
  confirmation.
- PhotoKit tests run only in the test account and are skipped, visibly, everywhere else.
- Tests follow the testing rules in `AGENTS.md`.
- Existing LightCraft tests keep passing.

## 9. Open decisions

| Decision | Owner | Needed before |
|---|---|---|
| Name and creation of the test account | User | Phase 1 |
| Stable signing certificate for test builds | User | Phase 1 |
| Whether and when to propose parts upstream | User, then upstream maintainers | After Phase 3 |

## 10. Phases

Each phase ends with a report of what was verified, what was not, and the current footprint against section 5. The next
phase starts after the user's approval.

| Phase | Content | Done when |
|---|---|---|
| **0. Design** | Answer section 6.1 from code, headers and documentation, and list what needs a live test. Detailed design, reuse plan, effort, risks | The user approves the design. No implementation code |
| **1. Safety** | Test account, guard, test build, dataset, stand-in library. Settle open live questions in the test account | The guard is shown to refuse in the wrong account, with no PhotoKit call made |
| **2. Browse** | Authorization, grid, albums, metadata, change observation, cache | FR-01, FR-09 and FR-10 work on the test library, read-only |
| **3. Develop** | Raw development, save, reopen, revert, conflicts | The first usable version (1.1) works with a DC-S1RM2 RW2 |
| **4. Manage** | Ratings, keywords, albums, deletion, batch operations | FR-04, FR-05, FR-06 and FR-08 work on the test library |
| **5. Cull** | Culling on Apple Photos assets, similar and duplicate search | FR-07 works on the test library |
| **6. Finish** | Regression tests, measurements, package, documentation | Section 11 is met |

## 11. Acceptance criteria

Using only the test library, in the test account:

1. Photos added in Apple Photos appear in LightCraft without export or import.
2. Albums and nested folders match those in Photos, including changes made in Photos while LightCraft runs.
3. A DC-S1RM2 RW2 is developed from sensor data, not from its embedded JPEG.
4. An edit is saved to the same asset. Asset identifier, album membership and asset count are unchanged.
5. The original resource is byte-identical before and after saving.
6. A saved edit reopens with the same LightCraft settings after a restart and an emptied cache.
7. Revert to Original restores the original, from LightCraft and from Photos.
8. An edit made in Photos in between is detected, and is not replaced without the user's choice.
9. Ratings, favourites, captions and keywords set in LightCraft appear in Photos, and the reverse.
10. Pick, reject and colour labels survive a restart and are shown as local to LightCraft.
11. Similar and possibly blurred photos can be found, and rejected photos reviewed and deleted after confirmation.
12. Failed, partial and cancelled operations are reported correctly.
13. The cache stays within its limit, and clearing it loses no edits.
14. The guard refuses to run outside the test account.
15. LightCraft's normal library works as before.
16. The latest upstream release is merged, and the footprint is within the section 5 budget.

Live iCloud synchronization is documented as unverified.

## 12. Deliverables

- Source code and tests on `apple_photos`, in small commits.
- A design document, including the reference branch analysis.
- Setup instructions for the test environment, and build instructions.
- A separately identifiable test application.
- A test and measurement report, with known limitations.
- Instructions for merging a new upstream release.

## 13. Risks

| Risk | Effect | Mitigation |
|---|---|---|
| The grid needs persistent catalog records for every asset | Breaks the low-footprint design | Settle it first, in Phase 0 |
| Newer PhotoKit calls behave differently from their headers | Ratings, keywords or raw selection need redesign | Test each early in Phase 1 |
| Adjustment data has a size limit | Edits with many masks cannot be saved | Measure in Phase 1, keep the format compact |
| Upstream adopts another PhotoKit design | Duplicate work | Keep our crate small and behind the trait |
| Real PhotoKit tests need the user | Slower progress | Test as much as possible with the stand-in library |
| iCloud behaviour differs from the simulation | Problems appear only in real use | Separate, authorized test with a dedicated Apple Account |

## 14. Working rules for the agent

- Follow `AGENTS.md`, and state every deviation.
- Check assumptions against source code and Apple's documentation, and separate verified facts from assumptions.
- Do not reduce scope silently, and do not report anything as working that has not been tested.
- Stop and ask when isolation is uncertain, or when a step needs administrator rights.
- Ask before pushing, publishing or opening issues and pull requests.
