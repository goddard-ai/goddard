#!/usr/bin/env bash
set -euo pipefail

test_log=$(mktemp)
trap 'rm -f "$test_log"' EXIT

run_tests() {
  cargo test --locked --no-fail-fast "$@" | tee "$test_log"

  # A stale test filter normally exits successfully even when it runs zero tests.
  until [[ $1 == -- ]]; do
    shift
  done
  shift
  local passed
  passed=$(sed -n 's/^test \(.*\) \.\.\. ok[[:space:]]*$/\1/p' "$test_log")
  for filter in "$@"; do
    if [[ $filter == --* ]]; then
      continue
    fi
    if ! grep -Fq -- "$filter" <<< "$passed"; then
      echo "No passing native test matched: $filter" >&2
      return 1
    fi
  done
}

case "${1:-}" in
  macOS)
    run_tests --lib -p waku -p waku-base -p waku-daemon -p waku-drivers -p waku-exec -p waku-ui -- \
      app::piper::tests::briefing_sentences_preserve_words_and_punctuation \
      app::piper::tests::espeak_data_directory_follows_each_launch_layout \
      app::piper::tests::voice_dataset_path_derives_the_dataset_layout \
      app::piper::tests::wav_bytes_writes_a_decodable_header \
      bookmarks::tests:: \
      daemon::tests::bundled_daemon_wins_over_a_debug_ancestor \
      daemon::tests::crash_report_fields_ \
      platform::macos_tests:: \
      platform::voice_gate::tests:: \
      ssh::control_dir_tests:: \
      updater::macos::tests::preview_update_switches_from_available_to_spinner \
      pressure::tests::memorystatus_level_reports_on_this_host \
      daemon::memory_guard::tests::memory_guard_accepts_only_the_acp_guardians_exact_launch_marker \
      daemon::memory_guard::tests::memory_guard_contains_a_busy_process_tree_without_killing_a_sibling_or_replaying_work \
      daemon::tests::scratch::the_scratch_root_is_excluded_from_time_machine \
      stats::tests::the_process_table_reports_this_processs_footprint \
      stats::tests::subtrees_report_each_direct_child_and_claim_by_cwd \
      driver::acp::tests::memory_guard_registration_survives_the_sdk_spawn_path \
      driver::codex::tests::computer_use_cleanup_verifies_the_registered_executable \
      capture::tests:: \
      command_env::tests::dedicated_provider_thread_can_normalize_sigchld \
      command_env::tests::spawn_unblocks_sigchld_in_the_child_and_restores_the_caller \
      runtime_resources::tests::debug_cli_prefers_its_bundle_and_refuses_a_stale_fallback \
      input::tests::ctrl_a_stops_at_the_paragraph_start_while_alt_up_keeps_stepping \
      input::tests::the_emacs_line_chords_reach_the_paragraph_ends_across_a_soft_wrap
    ;;
  Windows)
    run_tests --lib -p waku -p waku-exec -p waku-protocol -- \
      updater::windows::tests:: \
      capture::windows::tests::deadline_ \
      capture::windows::tests::output_overflow_cancels_other_pipe_workers \
      command_env::tests::a_bare_name_ \
      command_env::tests::desktop_path_is_extended_with_the_windows_package_manager_prefixes \
      command_env::tests::windows_ \
      model::tests::resolve_display_names_handles_windows_duplicate_path_spellings
    run_tests -p waku-daemon --test readiness -- \
      failed_backend_initialization_does_not_announce_readiness
    ;;
  macOS-bundle)
    : "${GODDARD_TEST_APP_BUNDLE:?Set GODDARD_TEST_APP_BUNDLE to the packaged app path}"
    run_tests --release --lib -p waku -- \
      updater::macos::tests::routing_user_driver_satisfies_sparkle_protocols --exact --ignored
    ;;
  *)
    echo "Usage: bash scripts/test-native.sh macOS|Windows|macOS-bundle" >&2
    exit 2
    ;;
esac
