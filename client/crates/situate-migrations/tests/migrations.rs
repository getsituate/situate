#[path = "migrations/m0001_workspace_metadata.rs"]
mod m0001_workspace_metadata;
#[path = "migrations/m0002_conversation_history.rs"]
mod m0002_conversation_history;
#[path = "migrations/m0003_plugin_manifests.rs"]
mod m0003_plugin_manifests;
#[path = "migrations/m0004_workspace_history.rs"]
mod m0004_workspace_history;
#[path = "migrations/m0005_plugin_refs.rs"]
mod m0005_plugin_refs;

fn upgrade_conversations(root: &std::path::Path) -> situate_migrations::WorkspaceLease {
    situate_migrations::prepare_with_history(
        root,
        |_, _, _, _| panic!("No pinned revisions"),
        |root| {
            assert!(root.join(".situate/conversations").is_dir());
            Ok(())
        },
    )
    .unwrap()
}
