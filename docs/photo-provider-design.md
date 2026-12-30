# Design proposal: photo providers and linked libraries

Status: **proposal, 2026-12-30. No code has been changed.** It makes the Apple Photos hooks general, so that the Apple
part can become an extension later and the rest can be offered upstream.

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

Not included: writing back. Phase 3 needs three more calls (save an edit with its settings, read them back, revert).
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
