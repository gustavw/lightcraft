# Apple Photos integration: design (Phase 0)

- **Status:** approved 2026-12-30. Phases 1 and 2 are done and verified by the user in the test account (section 11).
  Phase 3 is done. Since the connection was made general, this document covers what is Apple's; saving edits is
  designed in [photo-provider-design.md](photo-provider-design.md), section 11.
- **Specification:** [APPLE_PHOTOS_SPEC.md](../APPLE_PHOTOS_SPEC.md). Section numbers below refer to it.
- **Evidence labels:** *tested* = run on this Mac; *read* = seen in code, SDK headers or Apple's documentation;
  *open* = needs a live test in the test account.

## 1. Main decision: a companion library

Apple Photos gets a LightCraft library of its own, separate from the user's normal library. LightCraft can already have
several libraries and switch between them. The companion library holds **records only**: identifiers, metadata, develop
settings and small stand-in pictures. Originals stay in Apple Photos and pass through a bounded cache.

```text
Apple Photos (truth)
   │ PhotoKit
crates/photokit            safe API and test guard
   │ PhotosLibrary trait ──────────── stand-in library for tests
engine::linked             sync, cache, save, manage
   │
Companion library          ordinary LightCraft catalog, unchanged format
   ├── applephotos.json    asset identifiers, sync state, change token (own versioned file)
   ├── Smart Previews/     stand-in pictures from PhotoKit
   └── cache/<asset>/      originals, bounded
```

One record per asset is an ordinary `Photo` with `Source::File`, whose path is where the cache *would* put the original.
When the file is absent, LightCraft treats the photo as offline and uses its smart preview, as for an unplugged drive.

### Why this answers questions 1 and 2 of section 6.1

| Claim | Evidence |
|---|---|
| Records whose original was never on disk can be added, listed, rated and edited | *Tested* with a temporary program |
| A picture we supply shows as the grid thumbnail | *Tested*: written as a smart preview, record marked as an image |
| When the original arrives, `photo.reload` turns the record into a raw, and keeps rating and settings | *Tested* with a DC-S1RM2 file; it then exported at 7232 x 5424 |
| A photo can be edited while its original is absent, and renders from the original later | *Tested* with a DC-S1RM2 file |
| 100,000 records are practical | *Tested*: added in 0.1 s, library reopened in 0.7 s, 320 MB on disk. The records were minimal and had no thumbnails |
| No catalog format change or new `Source` variant | *Read* and *tested*: only existing fields and operations were used |

### Alternatives rejected

| Alternative | Reason |
|---|---|
| New `Source` variant (reference branch) | Changes the catalog format and touches many files |
| Records in the user's normal library | Mixes two sources of truth. A fault could affect the user's own catalog |
| A grid of our own, with no catalog | Would rebuild culling, filters, ratings and develop state |

### What it costs

- Apple Photos and the normal library are not shown together. The user switches, as between any two libraries.
- LightCraft keeps a local index of the library. It is not an import: no originals are stored, and it can be rebuilt,
  except for picks, rejects, labels and unsaved edits. The spec's "no second master library" still holds.
- File-based commands make no sense here and must be refused (section 3).

## 2. How each part works

**Sync.** The first run lists all assets and adds records in batches. Later runs use the persistent change token, and
fall back to a full comparison when it has expired. Photos wins for the fields it owns.

**Thumbnails.** Small pictures are asked for what is on screen, plus a margin ahead. They are keyed by asset and modification
time through the record's `content_hash`, so a changed asset gets a new one.

**Develop.** Opening Edit fetches the original into the cache, then reloads the record. Develop controls stay disabled
until then, because the stand-in is an already developed picture and white balance means something else on it.

**Save.** Check the asset's edit state, require the cached original, render full size, write JPEG or HEIC, attach the
settings, commit, and read back. The original must be present: LightCraft otherwise exports from the smart preview at
full pixel size without failing (*tested*), which would replace the photo with an upscaled copy.

**Adjustment data.** A versioned JSON document, compressed. A plain edit is about 3 KB, or 1 KB compressed (*tested*).
Apple documents no size limit (*read*). Photos stores one adjustment per asset, so saving replaces another app's.

**Cache.** Least recently used, 10 GB by default. That is about 150 S1R II files. Photos with unsaved settings keep
their *settings* in the companion library, so evicting an original never loses work.

**Culling.** Existing focus, clipping and similarity functions apply. Similarity already uses a compact signature per
photo, so the wider search in FR-07 needs new grouping logic, not a new model.

**Batches.** Apple documents one confirmation per change request on iOS (*read*). Edits and deletions are therefore
grouped into one request where possible.

## 3. Commands in the companion library

One check at the command entry point (`Session::execute`) looks at whether the open library is a companion library.

The table is the goal. What Phase 2 allows is said below it.

| Commands | Behaviour |
|---|---|
| View, filter, sort, compare, cull, develop, presets, copy and paste settings, export | Unchanged |
| Stars, caption, keywords | Also written to Apple Photos |
| Delete | Replaced by deletion in Apple Photos, with its confirmation |
| Albums | Mapped to Apple Photos albums |
| Import, move, rename, relink, Trash, sidecar writes, folder tools, missing photos | Refused, with a reason |

Commands not on the list of allowed ones are refused, so an upstream update cannot add an unsafe one unnoticed. While
the integration is read-only (Phase 2), the list is: looking, finding, choosing, and picks, rejects and colour labels.

## 4. Safety guard

As in section 3.3. The guard lives in `crates/photokit`, whose `Library` value can only be created by passing it, so
no caller can reach PhotoKit without it. Checks 1 to 3 run before PhotoKit is touched.

PhotoKit's documentation offers no way to identify the open library or to see whether iCloud Photos is on (*read*).
Our substitute checks are therefore needed, and the iCloud check remains the user's confirmation.

## 5. Reuse from the reference branch

| Part | Lines there | Plan |
|---|---|---|
| `crates/photokit` | about 1,300 | Port. Add the guard, change observation, rating, albums, deletion and image requests |
| `photos_save`, `photos_restore` | about 550 | Rewrite around their approach; the record model differs |
| `photos_sync` | about 400 | Reuse the conflict rules and their test cases |
| Packaging keys | 10 | Port |
| The SQLite reader and what builds on it | - | Not used |

`objc2-photos` 0.3.2 covers most calls. The macOS 27 additions need selectors, each checked before use.

## 6. Expected footprint

Limit: 15 existing source files and 150 lines (section 5.1).

| Files | Change |
|---|---|
| `crates/engine/src/lib.rs`, `cmd.rs` | Module, command list, companion check |
| `crates/ui-egui/src/lib.rs`, `app.rs`, `panels/left.rs`, `panels/activity.rs` or `detail.rs` | Module, polling, one sidebar hook, fetch state |
| `crates/ui-egui/src/menus/ui_commands.rs`, `menubar.rs`, `run.rs` | Menu entries |
| `xtask/src/layers.rs`, `roots.rs` | Register the new crate |
| Manifests, `Info.plist.in`, `entitlements.plist`, `AGENTS.md` | Configuration, a few lines each |

As built after Phase 2 and the general interface: 19 source files, 92 lines added and 12 removed, so 4 files over the
limit and well within the lines. The desktop app's `photos.rs` registers Apple Photos. The three
added last (`render.rs`, `panels/detail/info.rs`, `dialogs/import/task.rs`) hold 1 to 9 lines each, from the code review.

Estimate: 11 source files and 80 to 120 lines. Main uncertainty: the UI may need more hooks than listed.

## 7. Open questions for the test account

| # | Question | Needed for | If the answer is bad |
|---|---|---|---|
| 1 | Do rating, caption and keyword calls work by selector? | Phase 4 | Keep them local to LightCraft |
| 2 | Does the raw choice for RAW+JPEG pairs work for reading and saving? | Phase 3 | Read the raw resource directly, and test saving |
| 3 | How large can adjustment data be? | Phase 3 | Refuse to save larger edits, with a message |
| 4 | When does macOS ask for confirmation, and once per batch? | Phases 3 and 4 | Adjust batches and texts |
| 5 | Is HEIC accepted as rendered output for a raw original? | Phase 3 | Use JPEG, which Apple documents |
| 6 | Do identifiers survive a restart and a library repair? | Phase 2 | Match on date, name and size, and ask the user |
| 7 | How fast does PhotoKit list assets and supply thumbnails? | Phase 2 | Larger margin ahead, smaller stand-ins |

Section 13 answers question 1 (yes), and question 4 for albums, folders and deletion.

Settings are complete on their own (*read*): object and prompt masks hold their segmentation inside the settings, and
subject and sky masks are computed again. The first kind can make adjustment data large, which makes question 3 matter.

## 8. Risks

| Risk | Likelihood | Response |
|---|---|---|
| The UI assumes missing originals are a problem, and shows warnings on most photos | High | Test early in Phase 2; one hook to turn these off in a companion library |
| Upstream changes smart previews or `photo.reload` | Medium | Our tests cover the behaviours in section 1, so a merge shows it at once |
| Background work (faces, preview building, focus scan) reads every original and triggers downloads | Medium | Files appear only through our cache, so these fail instead of downloading; switch them off to avoid noise |
| Upstream merges another PhotoKit crate (#7368) | Medium | The trait keeps our side independent |

## 9. Effort

New code, including tests. These are estimates, not measurements.

| Phase | Lines | User's part |
|---|---|---|
| 1. Safety and stand-in library | 1,500 to 2,000 | Create the account, run the guard test |
| 2. Browse | 2,000 to 3,000 | One test session |
| 3. Develop and save | 1,500 to 2,500 | One or two test sessions |
| 4. Manage | 1,500 to 2,500 | One test session |
| 5. Cull | 800 to 1,200 | One test session |
| 6. Finish | 500 to 800 | Final acceptance |

About 8,000 to 12,000 lines in total, less than first assumed because the grid, culling, develop state and offline handling
are reused as they are.

## 10. Phase 1 plan

1. `crates/photokit`: guard, authorization and asset count only. Nothing that writes.
2. The `PhotosLibrary` trait and the stand-in library, including simulated cloud states.
3. A test application with its own name, bundle identifier and data folder.
4. A setup step that registers the empty test library and creates the marker album.
5. Tests that the guard refuses: wrong account, wrong bundle, missing or altered setup file, missing marker.
6. The user runs the application once in the test account, and once in the normal account, where it must refuse.

Step 6 in the normal account runs only after the automated tests show that refusal happens before any PhotoKit call.

## 11. Phase 2 as built

The parts are general since 2026-12-30: Apple Photos is one *provider* of a *linked library*, called the companion library
above. See [photo-provider-design.md](photo-provider-design.md).

| Part | Where |
|---|---|
| Metadata, albums, changes and pictures from PhotoKit | `crates/photokit/src/imp/` |
| Companion library, catalog changes, allowed commands, the threads that talk to Photos | `crates/engine/src/linked/` |
| Menu item, activity row, pictures for what is on screen | `crates/ui-egui/src/linked_library/` |

Which file has what is drawn in [linked-library/](linked-library/README.md).

Choices made while building:

- An asset's identifier is part of its record's path, so no second list can disagree with the catalog.
- A RAW+JPEG pair is one photo, shown under its raw file's name. The picture is the one Photos shows.
- Photos hidden in Apple Photos are left out. When one is hidden later, its record, picture and fetched original are
  removed here, so it is not in Recently Deleted either. LightCraft's own marks on it are lost. Favourites are an album.
- A photo deleted in Apple Photos goes to Recently Deleted here, and comes back with its marks if it is recovered.
- `PHPhotoLibraryPersistentChangesObserver` (macOS 27) tells that something changed, and `PHPhotoLibraryAvailabilityObserver` that the library is no longer there. Both only wake LightCraft, which then asks with its change token. It asks by itself every 5 minutes too, and 6 seconds after a failure, then ever more seldom. Which changes wake it, those from iCloud above all, has still to be seen with the real Photos.
- Capture times are shown in this Mac's time zone. PhotoKit gives the moment, not the camera's zone.
- Camera, lens and exposure are empty until the original has been read. PhotoKit does not give them.
- Commands of the window (export, print, import) have their own list of allowed ones in `linked_library/rules.rs`, because they
  never reach the engine's check. A command on neither list is refused.
- A picture that could not be had is asked for again after 30 seconds.
- A grid asks for pictures of 512 pixels. What is made of them are ordinary thumbnails, which the library keeps. Photos is
  asked for what it has on this Mac first, and iCloud only when that is missing or too small.
- The thumbnails of the rest of the library are made in the background, 384 pixels, when nothing else is waiting. Nothing is
  downloaded for it: a photo that is only in iCloud gets its thumbnail when it is scrolled to. An activity row shows how
  far it is, and can stop it until the library is opened again.
- Videos are left out. An album that holds only videos is shown empty.
- Stand-in pictures are 1,440 pixels on the long edge and take at most 2 GB. They are made for a photo that is opened, and
  for culling.

- Originals are fetched when asked for (Photo > Metadata > Fetch Originals), on a thread of their own, into
  `Fetched Originals` in the library's folder. That is not where the records point, so a photo keeps the look it has in
  Photos after its original has come.
- A fetched original is kept by asset, not by modification date: Photos never changes an original, and a new rating must
  not cost the download again.
- The cache holds 10 GB unless `linkedLibrary.clearOriginals {limit}` says otherwise. The least recently used go first.
- Camera, lens and exposure are saved in the catalog, so they stay when the file is evicted.
- A photo whose original is only in iCloud gets a cloud mark in the grid, and the Info panel says where the original is.
  PhotoKit has no property for this, so the original is asked for with the network turned off. If Photos answers that the
  network is needed, the original is only in iCloud. The first bytes that arrive end the request. Each photo is asked
  about once, when it is first shown.
- `linkedLibrary.status` lists the providers registered in the program, and says how much space the fetched originals take. It asks nothing of Photos. The CLI and MCP can't open Apple Photos themselves yet.

What is verified: the user browsed the test library on 2026-12-30 (photos, albums and new albums showed), and later that
day fetched originals from the real Photos app in the test account, and reported that it and the Info panel work.

What is not verified: anything with iCloud. The test account has none, so the cloud mark and fetching from iCloud have run
on the stand-in library only (APPLE_PHOTOS_SPEC.md, 3.5).

## 12. Phase 3, step 1: saving through PhotoKit

`crates/photokit` can save an edit with its settings, read them back and revert. The guard clears each photo twice: before
anything is prepared, and right before the change. LightCraft uses it through the general interface
([design](photo-provider-design.md), section 11).

`4 Try saving edits.command` answers questions 2, 3 and 4 of section 7 in the test account. For one JPEG, one raw and one
RAW+JPEG pair it saves an upside-down picture with 1 KB, 100 KB and 1 MB of settings, reads each back, checks that a change
on an old state is refused, reverts, and compares the original byte for byte. The pictures are JPEG, so question 5 (HEIC)
is not answered by it.

The user ran it in the test account on 2026-12-30 (macOS 27, no iCloud), and it passed:

| Question | Answer |
|---|---|
| 2. RAW+JPEG | An edit can be saved on a pair and reverted, as on a JPEG and a raw. The original was byte-identical after it |
| 3. Size of settings | 1 MB was kept and came back unchanged. Larger was not tried, so 1 MB is our limit |
| 4. Confirmation | macOS asked once in all, for 12 changes. We take that to be the question about access to Photos |

Saving and reading back three times and reverting took 0.6 to 1.4 seconds a photo. The item count did not change. Not
tried: photos in iCloud, and a change that the user is asked about and refuses.

The user then went through part J of the test protocol in LightCraft itself and reported that all of it seems to pass:
developing, saving, opening a saved edit again, a conflict with an edit made in Photos, reverting, and the same for HEIC,
JPEG and RAW+JPEG. Not checked: photos in iCloud, and the web build with these changes.

## 13. Phase 4, step 1: ratings, albums and deletion through PhotoKit

The macOS 27 headers declare all that FR-04 to FR-06 need: `rating`, `caption`, `addKeyword:` and `removeKeyword:` on
`PHAssetChangeRequest`, beside the older calls for favourites, albums, folders and deletion. The bindings lack the first four,
so they are sent by selector, and only to an object that answers it.

`crates/photokit` offers them through the general interface ([design](photo-provider-design.md), section 12). The guard
clears each change twice, as it does edits, and also refuses any change to the marker album. A folder is only deleted
when it is empty, since Photos would delete all it holds. LightCraft uses it as the design's section 12 says.

`5 Try ratings and albums.command` tries each change in the test account, reads it back and puts it back. It answers question
1 of section 7, and the rest of question 4: when macOS asks. At its end it deletes one duplicate photo, which the user
first refuses and then allows.

First run, 31 December 2026: Photos accepted all ten changes of rating, favourite, caption and keywords, each for four
photos at once, and a new folder. Then the program stopped, before anything was deleted. Asked for an *album* with a
folder's identifier, Photos logs `invalid fetch type` and, it appears, answers nil. Its header marks the answer as never nil, but doesn't speak of this case.
The bindings trust the header and panic. `album_named` and `folder_named` now expect nil. The program also reports each
step as it goes, so that an early stop shows how far it came, and first deletes what such a stop left behind.

Later runs the same day, with that corrected, showed:

- **macOS asks for each deletion by itself**: of an album, of a folder and of photos, each time and with no way to
  allow it for good. A no comes back as `PHPhotosErrorUserCancelled`, and nothing is deleted. A yes moves the photo to
  Recently Deleted, from where it was recovered. The answer may take minutes (one took four).
- Nothing else asks: ratings, favourites, captions, making and renaming albums and folders, adding and removing photos.
- Ratings, favourites, a caption with other letters and two lines, and all album and folder changes read back right,
  at once, for a JPEG, a raw, a RAW+JPEG pair and an HEIC in one change.
- **Sending nil left the caption as it was** (macOS 27.2.1), though the change was reported as made. The header says:
  "Set to nil or an empty string to clear the caption." An empty text does clear it, so that is what is sent. Seen only
  through this code. Whether Photos or our call is the cause was not tried in a separate Swift program.

The last run passed: the empty text cleared the caption, keywords read back right, and the photos were as before.

**In LightCraft itself** (31 December 2026): the user went through part L of the test protocol in the test account and
judged every result to be right. The protocol was at times unclear about what to expect, so this is the user's judgement
and not a measured comparison.

Two things Photos does not offer to other programs, by the headers of the macOS 27 SDK:

- **Recovering a deleted photo.** There is a request to delete and none to undo it. The photo is recovered in Photos, and
  comes back here with its marks. Restore says so.
- **The title of a photo.** A change request takes rating, caption, keywords, favourite, date, location and hidden, but no
  title. The Info panel shows title and the other fields without letting them be changed. Date and location were
  added after this, see below.

**Added after that trial, 31 December 2026.** The user reports that all steps of part M of the test protocol, which covers
capture time, place and smart albums, seem to pass:

- **Capture time and place** (`creationDate`, `location`). Times are set in whole seconds. Clearing a place sends nil; since
  nil did not clear a caption, the trial program checks that it does here.
- **Shared albums**, in a folder of their own. They need iCloud, which the test account does not have, so they are
  tested against the stand-in only. Whether Photos reports each change of a shared album in its history is not known.
- **Smart albums**, in a folder of their own: the kinds PhotoKit documents, when they hold something. Left out are hidden
  photos, Recently Added, the whole library, what could not be uploaded, and any kind this code doesn't know, since that
  could hold deleted or hidden photos. Whether smart albums that a person made are among them is to be seen.

**Known limitation: Live Photos.** LightCraft doesn't tell them from other photos. What saving an edit does to the moving
part has not been tried. The original is not changed. To be looked at later, as decided on 31 December 2026.

**The other way to Photos.** Everything this integration reads and changes goes through PhotoKit, in `crates/photokit`.
LightCraft had one connection to Photos before it: exporting from an ordinary library can add the files to Photos, through
its scripting interface (`crates/engine/src/apple_photos.rs`). It is not part of this work, and export is refused while a
linked library is open.

## 13. The viewer for a person's own library

Status: built, 2026-12-31. **Never opened on any library.** The agent doesn't start it.

The test build can't open a person's own library, and shared albums and iCloud can't be tried without one. The viewer is a
build of its own that shows the library and can't change it:

- `Viewer` in `crates/photokit/src/viewer.rs` implements reading only. It has no editor and no organizer, and knows
  PhotoKit by traits without any call that writes. Every write in `imp` wants a pass that only the test library's guard
  (or its submodule, below) gives.
- It has its own bundle identifier. The test build and an ordinary LightCraft can't open the viewer's library, and the
  viewer can't open the test library.
- It keeps settings and libraries in `~/Library/Application Support/LightCraft Photos Viewer`, away from an installed
  LightCraft. Started without that folder, or with something to open, it ends before it opens anything.
- It shows Photos and nothing else. Opening another library, importing and every other command that reaches files on disk is
  refused (`Linked::only`). So files inside a photo library package can't be reached through it either.
- Adding exported files to Photos by script is switched off in it, and in the test build.

What it does all the same, which is worth knowing:

- macOS asks for **full access**. PhotoKit has none for reading alone.
- Photos may download smaller pictures from iCloud as they are shown, and originals when Fetch Originals is chosen. Both
  take disk space, in Photos and in the viewer's folder.
- The viewer's folder holds a copy of titles, captions, places and small pictures. Deleting the folder removes it all.
- If another library is made the System Photo Library, the photos of the first go to Recently Deleted in LightCraft. Photos
  is not affected.

Build it with `tools/photos-test-app.sh FOLDER viewer`, in the account of the person whose photos it is to show.

Measurements are in the [report](linked-library/report.md).

**Bursts and kinds of picture.** Photos shows one photo of a burst and keeps the others, and PhotoKit lists it the same way.
LightCraft shows that one. Screenshots, panoramas, selfies, bursts and the like are found as smart albums.

### The live build

Status: built, 2027-01-01. **Never opened on any library.** The agent doesn't start it.

`Live` in `crates/photokit/src/guard/live.rs` shows a person's library as the viewer does, and can change the photos of the
album `LightCraft Live`: edits, rating, favourite, caption, keywords, date and place. The limits are in
[the specification](../APPLE_PHOTOS_SPEC.md), 3.7. It lies in `guard`, because only that module can make the pass that every
write in `imp` wants. The kinds of change are listed one by one, so a new kind is refused until it is added there.

- Undo and putting earlier values back are changes too, so they work only while the photo is in the album.
- A photo in the album is the photo itself and not a copy. Changing it changes it everywhere in Photos.
- Developing a photo fetches its original from iCloud.

Build it with `tools/photos-test-app.sh FOLDER live`.
