// SPDX-License-Identifier: Apache-2.0

use qoredb_lib::AppState;

#[tokio::test]
async fn test_app_state_initialization() {
    let state = AppState::new();

    let drivers = state.registry.list();
    assert_eq!(drivers, vec!["oracle"], "DBAver must expose only Oracle");

    let _policy = &state.policy;
    assert!(
        state.session_manager.list_sessions().await.is_empty(),
        "Session manager should start empty"
    );
}
