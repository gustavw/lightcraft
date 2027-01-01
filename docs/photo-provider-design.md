# Design proposal: photo providers and linked libraries

How the parts fit together now is drawn in [linked-library/](linked-library/README.md). This page has the reasons.

Status: **approved and built, 2026-12-30.** It makes the Apple Photos hooks general, so that the Apple part can become an
extension later and the rest can be offered upstream. Section 10 says what was built differently.

## 1. Idea

| Term | Meaning |
|---|---|
| **Photo provider** | Code that gives access to photos kept by another program or service. Apple Photos is the first |
| **Linked library** | A LightCraft library that holds only records of a provider's photos. Today's "companion library" |

LightCraft knows linked libraries. Only the provider, and the line that registers it, knows Apple Photos.

```
apps/lightcraft ── registers ──> crates/photokit (Apple Photos, guard, unsafe)
      │                                 │ implements
      v                                 v
  ui-egui ──> engine::linked ──> crates/provider (trait and plain data, no dependencies on other LightCraft crates)
```

Today `engine` depends on `photokit`. Afterwards neither `engine` nor `ui-egui` does.

## 2. The provider interface

`crates/provider` (L0) gets today's `PhotosLibrary` trait and its data types, with these changes:

| Today | Proposed | Why |
|---|---|---|
| Starting PhotoKit is known to the window | `ProviderInfo { id, name, folder }`, `available()` and `open()` | The window needs only a list of providers |
| `Library<P>` and the guard's `Refusal` in the engine | `open()` runs the guard, and a `check()` runs before each look for changes | The guard becomes PhotoKit's own business and can be replaced alone |
| The original is written to a `dyn Write` | It is written to a path | Works across a process boundary |
| `create_album`, `asset_count` in the trait | Moved to `photokit` | Only the guard uses them |

Reading assets, albums, changes, pictures and originals keeps its shape. Everything passed is plain data that can be
serialized, except progress and cancel, which a helper process would send as messages.

Writing back is an ability of its own, which a provider may lack (section 11).
They are added then, as an optional capability, so a provider that only reads stays valid.

## 3. What LightCraft asks

The hooks become questions about the open library or a photo, in place of `photos_live`:

| Question | Used by | Ordinary library answers |
|---|---|---|
| May this command run? | Engine and window command entry, import start | Yes |
| Where is this photo's original? (ordinary, fetched, with the provider, only online) | Grid mark, Info, metadata, missing-file marks | Ordinary |
| Is its picture still to come? | Thumbnail requests | No |

The five separate checks for "is Apple Photos open" in thumbnails, the sidebar and Info go through the second question.

## 4. What the user and scripts see

| Today | Proposed |
|---|---|
| File > Browse Apple Photos | File > Browse Another Photo Library > Apple Photos. The submenu lists the available providers and is hidden when there are none |
| Fetch Originals, Clear Fetched Originals | Unchanged |
| Texts that say "Apple Photos" | The provider's name is filled in |
| `photosLibrary.open`, `.fetchOriginals`, `.clearOriginals`, `.status` | `linkedLibrary.open {provider}`, `.fetchOriginals`, `.clearOriginals`, `.status` |

No general LightCraft text then contains another company's product name, which fits upstream's naming rule.

**The test library is made again.** Its state file and folders get neutral names. Picks, rejects and colour labels made in
the test account's current companion library are lost. Nothing in Photos changes, and no one else has such a library.

## 5. Steps

Each step is its own commit, and all tests pass after it.

1. **Move only.** The trait and data types go to `crates/provider`. No behaviour changes.
2. **Turn the dependency around.** The app registers the provider, and the guard moves behind `open()` and `check()`.
3. **Rename.** `apple_photos_live` becomes `linked`, `photos_live` becomes `linked_library`; neutral commands, texts and
   folder names.
4. **Gather the hooks** into the questions in section 3, and add the submenu.

Proof that it is general: the existing tests run with a stand-in provider that has another name, and a check that
`engine` and `ui-egui` don't depend on `photokit`. `cargo xtask layers` can hold that rule.

## 6. What it costs and gives

- Mostly moved and renamed code. The trait, sync, cache and worker keep their logic.
- It will probably **not** bring us under our limit of 15 upstream files: LightCraft still has to ask in about as many
  places. The gain is that later Apple work, Phase 3 included, should rarely need new hooks.
- One more crate, and one more change of command names. It is cheapest now, before anyone depends on them.

## 7. Path to an extension

Upstream's plug-in design (`craft-extensions`, `docs/ARCHITECTURE.md`) allows native plug-ins in a process of their own.
That is what PhotoKit needs. Two things are missing:

1. **The native host.** It is step P10 of 12 in their plan and not built. LightCraft is not among the pilot apps.
2. **A place for photo providers.** The design lists what plug-ins can add, such as effects, panels, importers and
   exporters, but not a source of photos to browse. Our interface could be a concrete proposal for it.

When both exist, `crates/photokit` becomes a helper program, and a small provider in LightCraft passes calls to it. The
helper then needs its own Photos permission; how macOS assigns it to a helper has to be tested.

## 8. Upstream

1. Describe the idea in #1622 and ask whether it is wanted, before any code is proposed.
2. If it is, the general part and Apple Photos should be shown together, as two pull requests. A general interface
   without a real user is hard to judge.

Risk: upstream may prefer something else, or another contributor's branch. The fork still gains the cleaner boundary.
Immich support already in `main` might fit the same interface, since it also browses photos kept elsewhere. That has not
been examined, and is not part of this work.

## 9. Decisions

| # | Question | Recommendation |
|---|---|---|
| 1 | Do this before Phase 3? | Yes. Phase 3 would otherwise add more Apple-specific hooks |
| 2 | Neutral names in menus and commands? | Yes, as in section 4 |
| 3 | Make the test library again instead of converting it? | Yes. Conversion code would serve one test library |
| 4 | Build a helper process now? | No. Wait for upstream's native host |

## 10. As built

Asked for on approval: the interface must also suit a photo library that is a service on the network. No such provider
has been built. What that asks of the interface, and how it is met:

| Need | In the interface |
|---|---|
| The network fails | Every call that asks returns an error, never an empty list. The records stay, the user is told once, and the wait before the next try doubles, up to 5 minutes |
| Only a chosen part is shared | A provider lists what it has access to. Nothing assumes that it is everything |
| No change history | `changes_since` may answer "not known", which lists everything again. The token can be made from a count and a time |
| Asking often costs | A provider that can tells when something changes (`PhotoLibrary::watch`). That is only a hint to ask now, so nothing is lost with it: LightCraft still asks every 5 minutes. The others set how often they are asked |
| Signing in | `open()` may wait for the person. It runs on a thread of its own |
| Links that expire | The interface has none. A provider makes a new one for each picture or original |
| No favourites, ratings or hidden photos | They can be left out |

A provider on the network would still need work that Apple Photos doesn't: signing in, and keeping the sign-in safe.
Pictures come a few at a time, on threads of their own.

Other differences from the proposal:

- Providers are registered on the engine's `Session`, so `linkedLibrary.status` can list them.
- The marks and texts say "online" instead of "iCloud".
- Steps 1, 2 and 4 are one commit, after one with the new names alone. The calls changed shape while they moved, so a
  separate move would not have compiled.
- `linkedLibrary.status` in the CLI lists no providers, since only the desktop application registers any. Before, it said
  why Apple Photos could not be opened.
- `cargo xtask layers` fails if the engine or the window depends on `photokit`.

## 11. Saving edits (Phase 3)

Status: design, 2026-12-30. Built. The engine's part is `crates/engine/src/linked/edit.rs`.

A provider that can keep edits gives an `Editor`; one that can't gives none, and Save and Revert then say so. Nothing
here is about Apple.

| Call | Answer |
|---|---|
| `editor()` on `PhotoLibrary` | The ability, or none (the default) |
| `state(id)` | An opaque *revision*, and whether the photo is unedited, edited by LightCraft (with the settings) or edited by something else |
| `save(id, picture, settings, on)` | Shows the picture file for the photo and keeps the settings with it. Refused when the revision is no longer `on` |
| `revert(id, on)` | Back to the original, with the same condition |
| `limit()` | The largest settings it takes, so that too large ones are refused before rendering |

The flow in the engine and the window:

1. **Develop.** The original is fetched, and the photo's record then points at the fetched file. From there it is an
   ordinary raw in LightCraft, with every tool. The identifier stays part of the path. Nothing is written to the provider.
2. **Opening an edit.** When the state holds LightCraft's settings, they are put on the record. Settings from a newer
   version, or another program's edit, are left alone and reported.
3. **Save.** When the photo is left, or on command (see below). State is read, the original must be here, the picture is rendered in full size, and the
   provider is told which revision it builds on. The state is then read back, and only a match counts as saved. No answer
   in time is reported as unknown.
4. **Conflict.** Another edit since LightCraft last looked stops the save. The user chooses to keep it, replace it or cancel.
5. **Revert.** Asks first, then goes back to the original there and resets the settings here.

**Without a Save.** The open library is where every change goes, so the menus have neither Develop Original, Save nor Close.
`linked_library/developing.rs` in the window does what they did:

- The first change to a photo fetches its original, and is made once that is here. Until then the command answers
  `{opening: [ids]}`. Sliders, rotation, presets, paste and the like are run again. A crop, a mask or a brush stroke was drawn
  on another picture, and is not: LightCraft asks for it again. Choosing a tool opens the photo too.
- A photo with an edit that LightCraft saved is opened when it is chosen while the Edit panel is shown, in Detail or beside the grid, after 0.3 seconds,
  so that the controls have its settings. The provider says whose edit it is without the network (`Editor::is_ours`). The
  original is fetched when it isn't here. A photo with another program's edit, or none, is not opened by being looked at.
- Before that has happened, a slider that is moved on a photo with saved settings brings those back, and is not moved itself. It showed no value when
  it was moved.
- The edit is saved 1.5 seconds after the last change, and at once when another photo is chosen. Not while a slider is held or
  the crop frame is shown. Each save is a whole new picture that the provider may upload, so after a save that took longer
  than that, the next pause is as long as that save, at most 10 seconds. Undo is a change like any other. Nothing is saved
  when the settings are those that were saved last, or those it began with.
- What is changed while an edit is saved is saved after it. A command that can't run beside a save that nobody asked for waits
  for it, and answers `{waiting: true}`.
- A photo that was left is closed once the provider's picture of its edit is here, or after 10 seconds. With the controls
  on screen it is left only when another photo is chosen. In the grid without them it counts as left after 5 seconds without a change. Closed at once, it would show the picture from before the edit for a moment.
- Whether to replace another program's edit is asked once for each time the photo is chosen. What can't be saved is said
  once, stays in LightCraft, and is tried again after the next change or when the photo is next chosen.
- Quitting saves first.
- A change to more than 20 photos that are not open is refused, since it would fetch all their originals.

**At the same time.** One thread follows the provider and makes the changes in order, one has the originals and does one job at
a time, and the window applies what both tell. So these can overlap. Each row has a test that forces the order.

| While | This happens | Then |
|---|---|---|
| A change of ours waits for a photo | The photo changes there | It is not taken in, and is read again after the changes |
| An edit is saved | It is changed here | That is saved next |
| An edit is saved | Another program edits it | Neither is lost: LightCraft asks |
| An edit is saved by itself | Revert or Close is asked for | It waits for the save |
| A photo is reverted | It is changed here | The change stays, and is saved |
| An original is fetched | The photo is hidden there | Its original is deleted, and a change that waited for it is said to be lost |
| An edit is not saved yet | The photo is hidden there | It is gone here at once, and its edit is saved first. See below |
| An edit is saved or reverted | The photo is hidden there | What was wanted last is what it ends as |
| The edit of a hidden photo is not saved yet | The photo is deleted there | The edit goes too |
| Whether to replace another edit is asked | There comes a newer one | It is asked about again: the yes was not for that one |
| An edit is saved by itself | That is stopped in the list of activities | LightCraft says that it isn't saved |
| Several photos are opened | The originals take more than their limit | Those that are opened stay |
| Anything waits or is saved | Another library is opened | Refused until it is done |
| The original was read | A caption is undone | What the file says stays |

**A photo is hidden before its edit is saved** (`linked/hidden.rs`). Nothing of a hidden photo is kept here, and no edit is
dropped in silence either:

1. With nothing unsaved, the photo, its pictures and its original go at once.
2. Otherwise its settings are first noted in `linked.json`. Then the photo goes, and the edit is saved from its original. After
   that the original and the note go. The photo stays hidden at the provider.
3. When that fails, or another program has edited the photo, the original goes and the settings stay. LightCraft says so without
   naming the photo. They are back, and saved as usual, when the photo is shown again and opened.
4. When the photo is deleted there, the settings go too, also when that happened while LightCraft was closed: the changes since
   the last time say it, or else the listing of everything. Recovering the photo does not bring them back.

It is not known whether Apple Photos tells of hidden photos while its Hidden album is locked, nor whether it lets an edit of one
be saved. If it doesn't tell, a hidden photo looks deleted, and is shown in Recently Deleted here. The live build always ends
at 3: it may only change the photos of one album, and an album is read without its hidden photos.

**A refusal is always shown.** What an ordinary library would have done, and this one refuses, is said for six seconds, whether
it was asked for with a key, in a menu or by dragging (`rules::refusal_text`, called by `LightcraftApp::run_typed`). Many of the
callers pass over an error, since an ordinary library greys out what it can't do. Questions that a panel asks by itself are not
answered aloud. Other messages stay for as long as it takes to read them.

These are the commands for scripts:

| Command | What it does |
|---|---|
| `linkedLibrary.develop {ids?}` | Steps 1 and 2 |
| `linkedLibrary.save {ids?, replace?}` | Step 3. Asks first when another edit is there, unless `replace`. It asks even then about an edit that came after the one it knew of |
| `linkedLibrary.revert {ids?, confirmed?}` | Step 5. Asks first, unless `confirmed` |
| `linkedLibrary.close {ids?, discard?}` | Shows the provider's picture again. Asks first when settings would be lost, unless `discard` |

Choices made while building:

- The commands that develop run only when every photo they are for is open. On a photo that is only shown they would be
  applied to a finished picture. Export, merging and Denoise stay refused in a linked library for now.
- When the library is opened, photos with nothing unsaved are closed, so that their originals can make room.
- A raw file that LightCraft can only show from its embedded preview is not opened: the saved picture would be worse than
  the provider's.
- The saved picture is a JPEG of quality 95 in Display P3, in full size and with the photo's metadata.
- Opening, reverting and closing a photo clear the undo steps that change its settings, since those would bring back
  settings that no longer fit. Steps for other photos stay.

An original in use, or with settings that are not saved yet, is never cleared from the cache. While a photo is being
developed, its provider's rating and other facts are still followed, but not its picture.

For Apple Photos, `photokit` adds the guard: checks 2 to 6 run right before each save and revert, and only registered test
photos can be written to (specification, 3.3). The revision is made from Photos' adjustment state and time.

## 12. Ratings, albums and deletion (Phase 4)

Status: built, 2026-12-31. The engine's part is `crates/engine/src/linked/send.rs`.

A provider that can change what it keeps gives an `Organizer`, with two calls:

- `abilities()`: which of rating, favourite, caption, keywords, albums, folders and delete it offers.
- `change(change)`: one `Change`, plain data, for any number of photos. All of it is made or none.

**No new commands for this.** Rating, captions, keywords and albums are changed with the ordinary commands, so keys,
panels, automation, Undo and Redo work as in any library. `policy::SENDS` names the commands. After each, the catalog is
compared with how it was before, and what differs of what the provider keeps becomes changes for it.

1. The change is shown at once, and waits in the session's `Outbox`. The command's answer says `sending`.
2. The window hands the provider one change at a time, on the thread that follows it. At most 200 photos go in one.
3. When a change can't be made for all its photos, each is tried by itself. One that fails doesn't hold up the others.
4. What was refused is said, and those photos and the albums are read again: the provider decides.

| Situation | What happens |
|---|---|
| The provider lacks the ability, can't be reached, or no provider keeps such a field (a title, a smart album, moving an album) | The command is taken back whole, and says why |
| Something read before the change arrives after it | It is left out for the photos and albums that wait; they are read again after |
| Deleting an album is undone before it was sent | Nothing is sent |
| It is undone while the provider asks, or after the answer was no | The album is there still, so none is made. The undo steps are forgotten |
| LightCraft stops with changes that wait | `linked.json` says so, and the next start lists everything. The provider wins |
| A caption, keywords or an album were changed elsewhere | Undo steps that would bring back the older list are forgotten, so that Undo never removes what someone else added |

**Favourites** are an album here and a mark at the provider. Adding to that album or taking out of it sets the mark.
`linkedLibrary.favourite {ids?, on?}` does the same for the selection. The star rating is independent.

**Deleting photos** is `photo.delete`, which in a linked library always asks, whatever the settings say, and names the
provider and the number of photos. No command or parameter says yes. While the question is open, the control channel
refuses `ui.dialog.confirm` and all simulated clicks and keys. Taking photos out of an album is `album.removePhotos`, and
that is what the Delete key does in an album. Undo doesn't bring deleted photos back: they are recovered at the provider, and
are then the same photos here.

**Deleting albums** has no question of LightCraft's own, as in any library: photos stay, and Undo makes the album again.
A provider may ask by itself. If the answer is no, the album comes back.

**Capture time and GPS position** are sent as the other facts are, each photo with its own time. A time the clock here never
shows (the hour that summer time skips) is refused.

**Read-only albums and photos.** A provider marks an album or a folder whose content it decides itself (`Album::read_only`),
and a photo that someone else shares (`Asset::read_only`):

- Such an album has a lock in the sidebar. Adding, removing, renaming, deleting, and making an album in it are refused.
- A shared photo is a record outside the library (`Photo::local`): only its albums show it, not All Photos, the search or the
  map. It would otherwise stand beside the person's own copy. Rating, words, time, position, developing, deleting and
  adding it to an album are refused, for a selection with one shared photo in it too. Flags and colour labels work.
- When it is no longer shared, its record goes, and it is not put in Recently Deleted.

Picks, rejects, colour labels, bursts and stacks stay in LightCraft, and the Info panel says so. Not offered in a linked library yet:
the target album, ordering or moving albums, smart albums, and renaming or merging keywords across the library.

**A provider that lets nothing be changed** gives neither an `Editor` nor an `Organizer`. Everything above is then refused
before it asks anything, Develop Original too, since the work could not be saved. The Info panel says that the photos can
only be looked at. Flags, colour labels and culling work.

## 13. Putting earlier values back

Status: built, 2026-12-31. In `crates/engine/src/linked/journal.rs`.

A value that is replaced at the provider is gone there, and Undo lasts only while LightCraft runs. So the engine writes
what a command is about to replace to `linked-changes.jsonl` in the linked library's folder. This is done before anything is
sent. When it can't be written, the command is taken back and nothing is sent.

- `linkedLibrary.changes {limit?}` lists the changes that can be put back, latest first, with what happens to the
  values (`3 → 5`).
- `linkedLibrary.putBack {ids}` puts them back, as one undo step that is sent like any change.
- File > Put Back Earlier Values… shows the same list.

Kept are rating, caption, keywords, capture time, GPS position, the name of an album, which photos went from it or came to
it (favourites too), and a deleted album or folder with its photos.

| Situation | What happens |
|---|---|
| The value was changed again since, here or there | It stays. Such a change is not listed |
| Several changes of one value | Only the latest is listed. Once that is put back, the one before it is. What was put back is noted in the file, so a value that went back and forth does not do so forever |
| A deleted album was brought back | That its photos once came to it is no longer listed: taking that back would empty it |
| Putting back was refused, or undone | The change is listed again |
| There is an album of that name in that place again, with those photos | No second one is made |
| There is one of that name with other photos | The deleted one comes back beside it: a provider may have two of one name |
| Its folder was made again | It comes back into that one |
| The provider refused the change | The value is as before, so there is nothing to put back. If it later gets the refused value elsewhere, the change is listed, and nothing happens unless it is chosen |
| A photo is hidden, or no longer shared | Its values are removed from the file |
| The file is longer than 32 MB | The oldest changes go, until it is half as long. The latest always stays |
| The computer is in another time zone than when the photos were read | Every photo is read again when the library opens. Until then no capture time can be changed |
| A photo was taken in the hour that the clock shows twice when summer time ends | Its time can't be changed here: which hour it was could not be put back |

Undo follows the same rule: when a rating, a time, words or an album were changed elsewhere, the undo steps that would
take that back are forgotten.

**Receipts.** Apart from the values, `linked-receipts.jsonl` notes each change before the provider is asked, and its answer:
also deleted photos, new albums and saved edits. It has identifiers and no values, so it says what was done and not how to
put it back (`crates/engine/src/linked/receipts.rs`).

Not kept: a new album (delete it), deleted photos (recovered at the provider), and an edit that a later edit replaced (the
original is never changed).

## 14. Culling

Status: built, 2026-12-31. In `crates/engine/src/linked/cull.rs` and `crates/ui-egui/src/linked_library/cull.rs`.

Assisted Culling, bursts, stacks, Compare, Survey and Find Similar Photos are the ordinary ones. They read a picture of each
photo, which here has to come from the provider first. The window therefore:

1. asks for the pictures that are missing, 16 at a time, so that what is on screen still comes first,
2. measures them on worker threads,
3. runs the ordinary command, which finds the photos measured. Likely duplicates are compared on a worker thread.

This goes on in parts of 1,000 photos, so that the pictures of a large library stay within their 2 GB of disk space.

The command answers `{background: true, count}` at once. An activity row counts and can stop it, and what was measured is
kept. Photos whose picture could not be had are left out, and the message says how many.

- **Find Similar Photos** compares with the photos in view, not with the whole library as elsewhere: a large library would
  mean a picture of every photo from the provider.
- **Find Likely Duplicates** (`library.findDuplicates`) is new, and works in every library. It compares the selected
  photos, or those in view, whenever they were taken. It only shows them. Nothing is flagged or deleted.
- **Review Rejected Photos** (`linkedLibrary.reviewRejected`) shows the rejected photos and selects them. Deleting them is
  the ordinary Delete, which asks.

Focus is judged from a picture of 1440 pixels, not from the original. All results are hints.
