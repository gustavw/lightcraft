# Linked libraries: the design

Start here. A *linked library* shows photos that another program keeps. Apple Photos is the one that is built.
The drawings are a model: `cargo xtask model` fails when they and the code differ.

## Read in this order

| Drawing | What it answers |
|---|---|
| [overview.drawio](overview.drawio) | What talks to what? One page |
| [flows.drawio](flows.drawio) | What happens when a photo is followed, changed, saved, deleted or put back? A page each, one for what a photo goes through, and one for a hidden photo |
| [c4_architecture.drawio](c4_architecture.drawio) | Which parts are there, and which uses which? Context, containers, then a page for each container |
| [code_architecture.drawio](code_architecture.drawio) | Which file has what? |
| [user_interface.drawio](user_interface.drawio) | What do the menus show with a linked library open, what is left out, and how is a photo developed? |
| [decisions.drawio](decisions.drawio) | What must always hold? |

[traceability.md](traceability.md) has the same as tables: part to file, decision to part. Open the `.drawio` files in
draw.io. What has been shown to work, and measured, is in [report.md](report.md). The reasons behind the design are in [photo-provider-design.md](../photo-provider-design.md), and what is
Apple's in [apple-photos-integration.md](../apple-photos-integration.md).

## The parts, in short

```text
app ──────▶ photokit ──▶ PhotoKit ──▶ Photos library ──▶ iCloud
              │ implements
              ▼
window ─▶ engine ─▶ provider (interface)
```

The engine and the window know the interface only. That is why everything but `photokit` is tested without Apple Photos.

The overview is drawn after Apple's own picture of PhotoKit. Two things differ from it:

| Apple's picture | Here |
|---|---|
| A change notification comes from the library | The same, but it only wakes LightCraft, which then asks what changed since it last looked. So nothing depends on a notification: one that is lost is made up for within 5 minutes, and what changed while LightCraft was closed is found too |
| Prints, slideshows, books and cards beside PhotoKit | Not built. They would be extensions that run inside Photos |

## Rules

Each is checked by a program, or by the test that is named.

| Rule | Checked by |
|---|---|
| Every file belongs to one part, and is in that part's container | `cargo xtask model` |
| Every import between two parts, and every call of a method that the other adds to `Session`, is an arrow, and every arrow is one of these | `cargo xtask model` |
| No parts of a container use each other in a circle | `cargo xtask model` |
| Every decision is kept by at least one part | `cargo xtask model` |
| The menus are those of the drawing, entry by entry and in order: File, Edit, Photo and Photo ▸ Metadata, and what is left out of them | the test `the_menus_are_those_of_the_drawing` |
| Every drawing has all that its source names | `cargo xtask model` |
| The engine and the window don't depend on `photokit` | `cargo xtask layers` |
| `unsafe` is only in the PhotoKit calls | `cargo xtask roots`, for the crates |
| Only listed commands run | the test `only_known_commands_run_in_a_linked_library` |
| No change is asked for without a receipt | the test `every_change_and_its_answer_is_noted_and_without_a_note_nothing_is_changed` |
| The stand-in does what a real provider does | the same trial (`crates/provider/src/trial.rs`) on both: in the tests, and by a person in the test account |

What the check can't see: whether a decision is really kept, and whether the words in a drawing are true. The arrows of
the overview and the flows are drawn by hand and not compared with anything. Those need a reader.

## Changing something

1. Change the code.
2. Run `cargo xtask model`. It says what no longer agrees.
3. Correct `c4_architecture.mdg`, and `flows.mdg` or `overview.mdg` if what happens is different now.
4. Run `cargo xtask model --write`. It makes `code_architecture.mdg` and `traceability.md`.
5. Run `mdg <file>.mdg` for each drawing that changed, **without** `--force`: that keeps where things have been placed.
   New boxes are placed by `mdg`. Move them in draw.io so that no line crosses a box, and save.
   Look at the drawing before you commit: draw.io leaves out a position of 0, and `mdg` moves such a box.

`mdg` is a separate tool (mdg-drawio). It is needed to change a drawing, not to build or test LightCraft.

| To add | Do this |
|---|---|
| Another provider | A crate that implements `Provider` and `PhotoLibrary`, and one line in the app that registers it. Run the trial on it. `Editor` and `Organizer` only if it can save edits or make changes |
| Another kind of change | A case in `Change` and `Ability`, what it replaces in `journal.rs`, and the call in `imp/organize.rs`. Try it in the test library first |
| A command | Its name in `policy.rs`. Without that it is refused, and not in the menus |
| A menu entry | Its place in `linked_library/menu.rs`, and its label on page 1 of `user_interface.mdg`, where the menu has it |
| A file | A `trace … : realized-by` line in `c4_architecture.mdg` |
| A decision | A box in `decisions.mdg`, and a `trace … : satisfies` line from the part that keeps it |
