# UI tests that fail because of the machine they run on

Analysis of 2026-12-30. 15 tests of `lightcraft-ui-egui` fail on a Mac with a Swedish region when the package is tested
without the whole workspace. The Apple Photos work did not cause them: the same 15 fail on untouched upstream code
(v0.24.0, `3fce8cc39`). The app itself is not at fault.

| Tests | Cause | Upstream |
|---|---|---|
| 5 in `tests::paste_feedback` | The engine is built without its `sam` feature | Fixed after v0.24.0 |
| 10 in `dialogs` | The tests type a decimal point, the Mac's region uses a decimal comma | Known, open in craft-libs |

## What was run

| Code | `sam` | Region | Failed of the 15 |
|---|---|---|---|
| Upstream v0.24.0 | off | Swedish | 15 |
| `apple_photos` | off | Swedish | 15 |
| `apple_photos` | on | Swedish | 10 |
| `apple_photos` | on | US, for the test process only | 0 |

Setting `LANG` and `LC_ALL`, or an empty home folder, changed nothing.

## Cause 1: the `sam` feature

The paste tests expect a paste with AI masks to be refused, which happens only in a build with the engine's `sam`
feature. The desktop app turns it on, so it is on when the whole workspace is built, as in CI. With
`cargo test -p lightcraft-ui-egui` it is off, and the paste succeeds.

Upstream: storytold/lightcraft issue 6867, fixed by pull request 6991 (merged 2026-12-26). It adds `sam` to the
engine's features in the dev-dependencies of `crates/ui-egui/Cargo.toml`. v0.24.0 does not have it.

## Cause 2: the region

The ten tests type values such as `12.5`. Number fields read numbers the way the region writes them, and with a Swedish
region that is `12,5`. The region comes from `Region::system()` in craft-libs (`crates/i18n/src/region.rs`), which on a
Mac asks `NSLocale::currentLocale()`. That is why `LANG` and `LC_ALL` have no effect. On this Mac the language is
English and the region Swedish (`AppleLocale` is `en_US@rg=sezzzz`).

Upstream: storytold/craft-libs issue 4626 describes the same failure in its own tests, on Windows and on a Mac. Pull
request 4630 there proposes `Region::pin_system`, a function for tests that fixes the region. It was open on 2026-12-30.

## Running the tests correctly until then

Turn on `sam`:

```sh
cargo test -p lightcraft-ui-egui -p lightcraft-engine --features lightcraft-engine/sam --lib
```

For the region, load a small library that gives only the test process a US region. It changes no system setting.
Save this as `us.m` outside the repository:

```objc
#import <Foundation/Foundation.h>
__attribute__((constructor)) static void us(void) {
    @autoreleasepool {
        NSUserDefaults *d = [NSUserDefaults standardUserDefaults];
        NSMutableDictionary *a = [[d volatileDomainForName:NSArgumentDomain] mutableCopy] ?: [NSMutableDictionary new];
        a[@"AppleLocale"] = @"en_US";
        [d setVolatileDomain:a forName:NSArgumentDomain];
    }
}
```

```sh
clang -dynamiclib -framework Foundation -fno-objc-msgsend-selector-stubs \
  -fno-objc-msgsend-class-selector-stubs -o us.dylib us.m
cd crates/ui-egui
DYLD_INSERT_LIBRARIES=/path/to/us.dylib /path/to/test-binary
```

`cargo test --no-run` prints the path of the test binary. Start the binary directly, not through `cargo test`. Without
the two `-fno-` options, linking failed on this Mac.

## Fixing it

1. **`sam`:** nothing to write. The fix comes with the next upstream release that includes pull request 6991. Making the
   same change here earlier is one line, but may conflict with that update.
2. **Region:** wait for craft-libs pull request 4630. When it is merged and LightCraft uses a craft-libs revision that
   has it, call `Region::pin_system` with `en-US` in the setup of the UI tests, before anything reads the region. This
   belongs in upstream LightCraft, not only in this fork.
3. **If 4630 is not merged:** give the ten tests a host whose number format is fixed to `en-US`. craft-libs did that for
   two of its own tests (issue 4063, pull request 4064). Whether LightCraft's test setup allows it is not examined.

Do not change the expected values or skip the tests: they are right, only their surroundings differ. After a fix, all 15
should pass on a Mac with a Swedish region without the library above. Since the tests would then no longer cover a
decimal comma, one test that types `12,5` with a fixed Swedish region is worth adding.

## The tests

Region:

- `dialogs::cull::cull_dialog_tests::the_culling_value_fields_take_values_past_the_sliders`
- `dialogs::cull::wave110_tests::cull_controls_edit_the_real_draft_then_confirm_and_reopen`
- `dialogs::export::size_controls_flow_tests::export_size_missing_mode_transitions_keep_defaults_precision_and_dimensions_height`
- `dialogs::import::body::recipe_controls_flow_tests::recipe_review_cancel_after_real_edits_discards_unsaved_recipe_and_preserves_sources`
- `dialogs::import::body::recipe_controls_flow_tests::recipe_review_change_reset_and_confirm_preserve_the_exact_queued_recipe`
- `dialogs::import::body::recipe_controls_flow_tests::recipe_review_return_to_default_omits_recipe_from_confirmed_import_payload`
- `dialogs::import::body::recipe_controls_flow_tests::recipe_review_save_eligibility_and_trimmed_recipe_execute_once_without_importing`
- `dialogs::merge::merge_sdk155_tests::sdk155_merge_exact_integer_fields_clamp_snap_and_keep_bracket_auto_zero`
- `dialogs::print_view::wave110_tests::sdk_print_wave110_typed_metric_length_and_disabled_color_are_preserved`
- `dialogs::settings::slide_overlays::slide_overlays_sdk_tests::overlays_placement_and_number_field_commit_exact_units_and_payloads`

`sam`:

- `tests::paste_feedback::both_context_menu_paste_actions_report_refusal_for_the_whole_selection`
- `tests::paste_feedback::both_paste_commands_report_immediate_errors`
- `tests::paste_feedback::bottom_bar_reports_refusal_without_announcing_success`
- `tests::paste_feedback::control_confirmation_keeps_refused_paste_choices_too`
- `tests::paste_feedback::selected_settings_refusal_keeps_choices_and_allows_retry_without_masks`
