# Traceability

Made by `cargo xtask model --write`. Do not edit it by hand.

| Container | Component | Files |
|---|---|---|
| engine | Culling | `crates/engine/src/linked/cull.rs` |
| engine | Developing | `crates/engine/src/linked/edit.rs`<br>`crates/engine/src/linked/hidden.rs` |
| engine | Earlier values | `crates/engine/src/linked/journal.rs` |
| engine | Held by the session | `crates/engine/src/linked/session.rs`<br>`crates/engine/src/linked/status.rs` |
| engine | Foundation | `crates/engine/src/linked.rs`<br>`crates/engine/src/linked/known.rs`<br>`crates/engine/src/linked/records.rs`<br>`crates/engine/src/linked/state.rs` |
| engine | Allowed commands | `crates/engine/src/linked/policy.rs` |
| engine | Receipts | `crates/engine/src/linked/receipts.rs` |
| engine | Sending | `crates/engine/src/linked/send.rs` |
| engine | Taking in | `crates/engine/src/linked/sync.rs` |
| engine | Provider threads | `crates/engine/src/linked/cache.rs`<br>`crates/engine/src/linked/follow.rs`<br>`crates/engine/src/linked/pictures.rs`<br>`crates/engine/src/linked/worker.rs` |
| photokit | PhotoKit calls | `crates/photokit/src/imp.rs`<br>`crates/photokit/src/imp/albums.rs`<br>`crates/photokit/src/imp/assets.rs`<br>`crates/photokit/src/imp/changes.rs`<br>`crates/photokit/src/imp/edit.rs`<br>`crates/photokit/src/imp/host.rs`<br>`crates/photokit/src/imp/organize.rs`<br>`crates/photokit/src/imp/originals.rs`<br>`crates/photokit/src/imp/picture.rs`<br>`crates/photokit/src/imp/watch.rs` |
| photokit | Entry | `crates/photokit/src/lib.rs` |
| photokit | Guard | `crates/photokit/src/contract.rs`<br>`crates/photokit/src/guard.rs`<br>`crates/photokit/src/personal.rs` |
| photokit | Live | `crates/photokit/src/guard/live.rs` |
| photokit | Stand-in | `crates/photokit/src/standin.rs` |
| photokit | Viewer | `crates/photokit/src/viewer.rs` |
| provider | Interface | `crates/provider/src/lib.rs` |
| provider | Stand-in provider | `crates/provider/src/standin.rs` |
| provider | Trial | `crates/provider/src/trial.rs` |
| window | Commands | `crates/ui-egui/src/linked_library/commands.rs`<br>`crates/ui-egui/src/linked_library/developing.rs`<br>`crates/ui-egui/src/linked_library/web.rs` |
| window | Culling | `crates/ui-egui/src/linked_library/cull.rs` |
| window | Every frame | `crates/ui-egui/src/linked_library/follow.rs` |
| window | What is open | `crates/ui-egui/src/linked_library.rs`<br>`crates/ui-egui/src/linked_library/open.rs` |
| window | Pictures | `crates/ui-egui/src/linked_library/ahead.rs`<br>`crates/ui-egui/src/linked_library/pictures.rs` |
| window | Questions | `crates/ui-egui/src/linked_library/question.rs` |
| window | Offered or refused | `crates/ui-egui/src/linked_library/fields.rs`<br>`crates/ui-egui/src/linked_library/menu.rs`<br>`crates/ui-egui/src/linked_library/rules.rs` |

## Decisions

| Decision | Kept by |
|---|---|
| D01: Photos is reached through PhotoKit only | PhotoKit calls |
| D02: The guard is below every caller, and refuses when in doubt | Guard |
| D03: The viewer has no code path that changes a library | Viewer |
| D04: A value is noted before it is replaced, and can be put back | Earlier values, Sending |
| D05: Only a person can say yes to deleting photos | Commands, Offered or refused |
| D06: An edit is saved only on the version it was made from | Developing, PhotoKit calls |
| D15: No change is asked for without a receipt | Receipts |
| D16: In a person's own library, only the photos of one small album can be changed | Live |
| D07: Apple Photos is one provider, and only the app names it | Interface |
| D08: What a provider can do is optional, and said when it is missing | Interface, Offered or refused |
| D09: A command that is not listed is refused | Allowed commands, Offered or refused |
| D10: All logic runs on a stand-in provider in the tests | Stand-in provider, Stand-in, Trial |
| D11: The provider wins for everything it keeps | Taking in |
| D12: The catalog alone says which photo is which asset | Foundation |
| D13: The window never waits for a provider | Provider threads, Every frame |
| D14: Every change goes to the open library, without a Save | Commands |
