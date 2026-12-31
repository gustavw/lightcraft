# Design proposal: photo providers and linked libraries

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
| Asking often costs | Each provider sets how often it is asked |
| Signing in | `open()` may wait for the person. It runs on a thread of its own |
| Links that expire | The interface has none. A provider makes a new one for each picture or original |
| No favourites, ratings or hidden photos | They can be left out |

A provider on the network would still need work that Apple Photos doesn't: signing in, keeping the sign-in safe, and
pictures fetched several at a time. Now they come one at a time.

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
3. **Save.** Only on command. State is read, the original must be here, the picture is rendered in full size, and the
   provider is told which revision it builds on. The state is then read back, and only a match counts as saved. No answer
   in time is reported as unknown.
4. **Conflict.** Another edit since LightCraft last looked stops the save. The user chooses to keep it, replace it or cancel.
5. **Revert.** Asks first, then goes back to the original there and resets the settings here.

| Command | What it does |
|---|---|
| `linkedLibrary.develop {ids?}` | Steps 1 and 2 |
| `linkedLibrary.save {ids?, replace?}` | Step 3. Asks first when another edit is there, unless `replace` |
| `linkedLibrary.revert {ids?, confirmed?}` | Step 5. Asks first, unless `confirmed` |
| `linkedLibrary.close {ids?, discard?}` | Shows the provider's picture again. Asks first when settings would be lost, unless `discard` |

Choices made while building:

- The commands that develop run only when every photo they are for is open. On a photo that is only shown they would be
  applied to a finished picture. Export, merging and Denoise stay refused in a linked library for now.
- When the library is opened, photos with nothing unsaved are closed, so that their originals can make room.
- A raw file that LightCraft can only show from its embedded preview is not opened: the saved picture would be worse than
  the provider's.
- The saved picture is a JPEG of quality 95 in Display P3, in full size and with the photo's metadata.
- Opening, reverting and closing clear the undo steps, since those would bring back settings that no longer fit.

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

Picks, rejects and colour labels stay in LightCraft, and the Info panel says so. Not offered in a linked library yet:
the target album, ordering or moving albums, smart albums, and renaming or merging keywords across the library.
