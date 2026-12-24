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
    run_tests --lib -p waku-base -p waku-daemon -p waku-drivers -p waku-exec -p waku-git -p waku-ui -- \
      bookmarks::native_tests:: \
      daemon_path::native_tests::bundled_daemon_wins_over_a_debug_ancestor \
      pressure::tests::memorystatus_level_reports_on_this_host \
      daemon::memory_guard::tests::memory_guard_accepts_only_the_acp_guardians_exact_launch_marker \
      daemon::memory_guard::tests::memory_guard_contains_a_busy_process_tree_without_killing_a_sibling_or_replaying_work \
      daemon::tests::scratch::the_scratch_root_is_excluded_from_time_machine \
      stats::tests::the_process_table_reports_this_processs_footprint \
      stats::tests::subtrees_report_each_direct_child_and_claim_by_cwd \
      driver::acp::tests::memory_guard_registration_survives_the_sdk_spawn_path \
      driver::codex::tests::computer_use_cleanup_verifies_the_registered_executable \
      capture::native_tests:: \
      command_env::tests::dedicated_provider_thread_can_normalize_sigchld \
      command_env::tests::spawn_unblocks_sigchld_in_the_child_and_restores_the_caller \
      runtime_resources::tests::debug_cli_prefers_its_bundle_and_refuses_a_stale_fallback \
      checkout_history::host_tests::symlinked_checkout_paths_share_the_canonical_identity \
      input::tests::ctrl_a_stops_at_the_paragraph_start_while_alt_up_keeps_stepping \
      input::tests::the_emacs_line_chords_reach_the_paragraph_ends_across_a_soft_wrap
    run_tests -p waku-client --test ssh_transport --test completion_sound -- \
      ssh::control_dir_tests:: every_bundled_completion_sound_decodes
    ;;
  Windows)
    run_tests --lib -p waku-base -p waku-exec -p waku-git -p waku-protocol -- \
      update_preferences::host_tests::an_absent_preference_file_leaves_automatic_checks_on \
      capture::windows::native_tests::deadline_ \
      capture::windows::native_tests::output_overflow_cancels_other_pipe_workers \
      command_env::tests::a_bare_name_ \
      command_env::tests::desktop_path_is_extended_with_the_windows_package_manager_prefixes \
      command_env::tests::windows_environment_probe_captures_the_inherited_path_without_a_profile \
      command_env::tests::windows_profile_environment_merges_registry_paths_behind_the_profile_path \
      command_env::tests::windows_terminal_shells_never_ask_for_a_login_session \
      worktree::host_tests::creates_detached_worktrees_beside_the_repository \
      model::tests::resolve_display_names_handles_windows_duplicate_path_spellings
    readiness_dir=$(mktemp -d)
    trap 'rm -f "$test_log"; rm -rf -- "$readiness_dir"' EXIT
    rustc --edition=2024 -C linker=rust-lld --test crates/waku-daemon/tests/readiness.rs -o "$readiness_dir/readiness.exe"
    GODDARD_READINESS_DAEMON="${CARGO_TARGET_DIR:-target}/debug/goddard-daemon.exe" \
      "$readiness_dir/readiness.exe"
    ;;
  *)
    echo "Usage: bash scripts/test-native.sh macOS|Windows" >&2
    exit 2
    ;;
esac
