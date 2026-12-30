# Preparing the Apple Photos work for upstream

How this fork's Apple Photos integration can become pull requests to storytold/lightcraft. State on 2026-12-30. Nothing
has been proposed or claimed upstream yet. This file stays in the fork.

## 1. Before any pull request

The issue is [#1622](https://github.com/storytold/lightcraft/issues/1622). It is open and labelled `needs decision`, and
no maintainer had answered its design questions. Upstream's claims standard asks us to coordinate first.

| Who | What they have | Overlap with ours |
|---|---|---|
| vmax77 | A branch with browsing, saving edits back and a `crates/photokit`; claims a read-only `.photoslibrary` reader | Large: browsing and the PhotoKit crate |
| giuseppelopesme | A proposal in three parts and a probe of PhotoKit from Rust | The same direction, no app code seen |
| manueldeprada | PR #7368: copies in Apple Photos that follow LightCraft's edits, with `crates/applephotos` | The PhotoKit crate and the `applePhotos.*` commands |

Questions a maintainer has to answer:

1. Is browsing Apple Photos in place wanted in LightCraft, or as a plugin (the issue is also labelled `plugin candidate`)?
2. Is one PhotoKit crate on the `unsafe` list acceptable, and whose? `main` already has `crates/cameras` on that list, which
   calls Apple's ImageCaptureCore.
3. Is a companion library of records the right shape? It needs no change to the catalog format.

Our commands are named `photosLibrary.*`, because #7368 uses `applePhotos.*` and has an `applePhotos.status` that means
something else.

## 2. What stays in the fork

- `.github/workflows/sync-upstream-release.yml`.
- HEIC support on by default (`apps/*/Cargo.toml`). Upstream leaves that choice to distributors.
- `APPLE_PHOTOS_SPEC.md`, `docs/apple-photos-integration.md`, `docs/ui-tests-by-environment.md` and this file.
- The test photo set, `tools/photos-test-app.sh` and the example `photos_guard`.
- The guard that only opens the registered test library in the test account. Upstream needs the ordinary permission
  question instead. **As the code is now, the feature can't be used in a normal build**, so this has to be replaced, and
  tested with real libraries, before the browsing pull request.

## 3. Suggested pull requests

Each starts from upstream's `main`, not from `release`, and is written as new commits, not as this branch's history.

1. **PhotoKit crate, reading only.** `crates/photokit` with the stand-in library, `xtask` layers and roots, `AGENTS.md`,
   the usage description and entitlement in `packaging/macos`, and attribution. Best agreed with vmax77 and
   manueldeprada first, so there is one crate.
2. **Follow Apple Photos into a companion library.** `crates/engine/src/apple_photos_live/` without the cache, the
   allowed commands, `photosLibrary.status`, and browsing in the window.
3. **Fetch originals.** The cache, the two commands, the cloud mark and the Info line.

A trial merge of this branch with `main` on 2026-12-30 (2,052 commits ahead of `release`) had two conflicts, both in the
list of crates that may use `unsafe`: `AGENTS.md` and `xtask/src/roots.rs`. It was not compiled.

## 4. To do before opening them

- [ ] An answer to section 1, and a claim on the part we take.
- [ ] Replace the test guard (section 2).
- [ ] Decide names. The menu says "Browse Apple Photos", which names the source, as the existing "Add to Apple Photos"
      does. Record the name check in `docs/feature-names.md` and in the pull request.
- [ ] Describe the commands in `docs/control-protocol.md`, `docs/mcp.md` and `docs/apple-photos.md`.
- [ ] Rows in `docs/parity-checklist.md` and `docs/whats-new.md`. The fork leaves these alone to avoid conflicts.
- [ ] Record `objc2-photos` and the other new bindings in `assets/ATTRIBUTION.md` (used under MIT).
- [ ] Rewrite code comments that point to `APPLE_PHOTOS_SPEC.md` or a phase.
- [ ] Accessibility check with a screen reader and the accessibility tree: the cloud mark, the Info line, and whether
      progress and refusals are announced.
- [ ] `cargo xtask ci`, the wasm check, and Windows and Linux builds.
- [ ] Test with iCloud Photos on. Nothing with iCloud has run against the real service.

## 5. Draft description, pull request 2

> Browse the Mac's Photos library in LightCraft without copying it in.
>
> Part of #1622: reading only. Fetching originals and saving edits back are left.
>
> **What the user saw.** To work on photos in Apple Photos, they had to be exported and imported as copies.
>
> **What changed**
>
> - File > Browse Apple Photos opens a library that holds a record per photo. Photos, albums, favourites, ratings,
>   captions and keywords follow Apple Photos while it is open.
> - Pictures come from Photos when they are shown. No original is copied.
> - Commands that would need the original, or change files, are refused with a reason. New commands are refused until
>   they are listed as allowed.
> - The catalog format does not change.
>
> **Limits.** Nothing is written to Apple Photos. The CLI and MCP can't open the library.
>
> **Accessibility.** To be filled in from the check in section 4.
>
> **Tests.** `crates/engine/src/apple_photos_live/tests.rs` and `crates/ui-egui/src/tests/photos_live.rs`, on a stand-in
> library.
>
> **Verification.** To be filled in with what ran on the final commit, and what did not.
