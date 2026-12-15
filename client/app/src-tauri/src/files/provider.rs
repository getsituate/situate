use super::*;

fn writes(operation: Operation) -> bool {
    matches!(
        operation,
        Operation::Stage
            | Operation::Save
            | Operation::Resolve
            | Operation::Discard
            | Operation::Create
            | Operation::Mkdir
            | Operation::Rename
            | Operation::Copy
            | Operation::Delete
            | Operation::Restore
            | Operation::HistoricalCopy
            | Operation::Revert
            | Operation::CaptureReference
    )
}

fn direct_paths(request: &Request) -> Vec<String> {
    let source = match request.operation {
        Operation::Stage | Operation::Discard | Operation::History | Operation::Revision => None,
        Operation::Create | Operation::HistoricalCopy | Operation::Restore
            if request.destination.is_some() =>
        {
            None
        }
        _ => request.path.clone(),
    };
    source
        .into_iter()
        .chain(request.destination.clone())
        .filter(|p| !p.is_empty())
        .collect()
}

fn structural_paths(
    root: &Path,
    store: Option<&ContentStore>,
    request: &Request,
) -> Result<Vec<String>, String> {
    let mut paths = direct_paths(request);
    let mut source = required(&request.path, "native.files.choose")?.to_owned();
    let mut moving = request.operation == Operation::Rename;
    if request.operation == Operation::Revert {
        let existing;
        let history = if let Some(store) = store {
            store.validate_location(root).map_err(err)?;
            store
        } else {
            existing =
                ContentStore::open_existing_history(root, &root.join(".situate")).map_err(err)?;
            &existing
        };
        let revision = required(&request.revision, "native.files.history.chooseRevision")?;
        if let Some((from, to)) = history.reversal_move(&source, revision).map_err(err)? {
            paths.extend([from.clone(), to]);
            source = from;
            moving = true;
        }
    }
    // Moves can rewrite links anywhere, including in the working method.
    let prefix = format!("{source}/");
    for entry in situate_core::content::list_content(root).map_err(err)? {
        if entry.path.starts_with(&prefix)
            || moving && !entry.is_directory && markdown(&entry.path).is_ok()
        {
            paths.push(entry.path);
        }
    }
    paths.sort();
    paths.dedup();
    Ok(paths)
}

#[cfg(target_os = "ios")]
pub(super) fn dispatch(
    app: &tauri::AppHandle,
    location: &Location,
    provider: &crate::workspace_preparation::PreparedWorkspace,
    content: &mut ContentSession,
    request: Request,
) -> Result<Value, String> {
    let writing = writes(request.operation);
    let pending = match request.operation {
        Operation::Stage | Operation::Save | Operation::Resolve => request.path.clone(),
        Operation::Restore if request.text.is_some() => request.path.clone(),
        _ => None,
    };
    if let Some(path) = &pending {
        content.pending_paths.insert(path.clone());
    }
    let structural = matches!(
        request.operation,
        Operation::Rename | Operation::Copy | Operation::Delete | Operation::Revert
    );
    let paths = if structural {
        provider.with_provider(false, &[], |root, _| {
            structural_paths(root, content.provider_store.as_ref(), &request)
        })?
    } else {
        direct_paths(&request)
    };
    let items = paths.iter().map(String::as_str).collect::<Vec<_>>();
    let result = provider.with_provider(writing, &items, |root, reason| {
        if structural && structural_paths(root, content.provider_store.as_ref(), &request)? != paths
        {
            return Err("native.provider.folder.changed".into());
        }
        with_content(content, root, reason, request, |session, request| {
            execute(app, location, session, request)
        })
    });
    // The local commit may have succeeded before the provider lost access.
    if result.is_err()
        && let Some(path) = pending
    {
        content.pending_paths.insert(path);
    }
    result
}

fn with_content(
    content: &mut ContentSession,
    root: &Path,
    reason: Option<&str>,
    request: Request,
    run: impl FnOnce(&mut ContentSession, Request) -> Result<Value, String>,
) -> Result<Value, String> {
    let writing = writes(request.operation);
    if let Some(store) = &content.provider_store {
        store.validate_location(root).map_err(err)?;
    }
    if request.operation == Operation::Discard {
        if let Some(reason) = reason {
            return Err(reason.into());
        }
        let path = required(&request.path, "native.files.draft.choose")?;
        if let Some(store) = &mut content.provider_store {
            store.discard_draft(path).map_err(err)?;
        } else {
            situate_core::content::discard_recovery_draft(root, path).map_err(err)?;
        }
        content.pending_paths.remove(path);
        return Ok(json!({"status":"ok"}));
    }
    let marker = root.join(".situate");
    let history_present = match marker.join("history.git").symlink_metadata() {
        Ok(metadata) => metadata.is_dir(),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => false,
        Err(error) => return Err(err(error)),
    };
    let listing = if writing || request.operation == Operation::Snapshot {
        situate_core::content::list_provider_content(root).map_err(err)?
    } else {
        Default::default()
    };
    let reason = if listing.download_required
        || !history_present && marker.join("drafts").try_exists().map_err(err)?
    {
        Some("native.provider.folder.downloadRequired")
    } else {
        reason
    };
    if writing && let Some(reason) = reason {
        return Err(reason.into());
    }
    if writing && content.provider_store.is_none() {
        content.provider_store = Some(ContentStore::open(root).map_err(err)?);
    }
    let history = matches!(
        request.operation,
        Operation::History | Operation::Revision | Operation::ResolveReference
    ) || request.operation == Operation::Snapshot && request.include_deleted;
    let mut existing = None;
    if history && content.provider_store.is_none() && history_present && reason.is_none() {
        existing = Some(ContentStore::open_existing_history(root, &marker).map_err(err)?);
    }
    if request.operation == Operation::Snapshot {
        let entries = listing.entries;
        if entries.len() > 100_000 {
            return Err("native.files.list.tooLarge".into());
        }
        let entries: Vec<_> = entries
            .into_iter()
            .map(|e| json!({"path":e.path,"isDirectory":e.is_directory}))
            .collect();
        let drafts = situate_core::content::read_recovery_drafts(root).map_err(err)?;
        let mut snapshot = json!({"writable":reason.is_none(),"canExport":false,"reason":reason,"entries":entries,"drafts":drafts});
        if request.include_deleted {
            let deleted = content
                .provider_store
                .as_ref()
                .or(existing.as_ref())
                .map(ContentStore::deleted_files)
                .transpose()
                .map_err(err)?
                .unwrap_or_default();
            snapshot["deleted"] = json!(deleted.into_iter().map(|e| json!({"path":e.path,"revision":e.revision,"isDirectory":e.is_directory})).collect::<Vec<_>>());
        }
        return Ok(json!({"status":"ok","snapshot":snapshot}));
    }
    if request.operation == Operation::History
        && content.provider_store.is_none()
        && existing.is_none()
    {
        return Ok(json!({"status":"ok","history":[]}));
    }
    // Ordinary reads must not observe external changes into Git. Only expose the
    // store to the editor inside coordination, never to other local-root callers.
    let retain = content.provider_store.is_some();
    if writing || history {
        content.store = content.provider_store.take().or(existing);
    }
    content.root = Some(root.to_owned());
    let result = run(content, request);
    content.root = None;
    if writing || history {
        let store = content.store.take();
        if retain {
            content.provider_store = store;
        }
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    fn request(mut value: Value) -> Request {
        value["workspaceId"] = json!("ios:/Garden");
        serde_json::from_value(value).unwrap()
    }

    #[test]
    fn browsing_and_denied_edits_do_not_create_history_or_change_metadata() {
        let root = tempfile::tempdir().unwrap();
        let marker = root.path().join(".situate");
        std::fs::create_dir(&marker).unwrap();
        std::fs::write(root.path().join("note.md"), "original").unwrap();
        let mut session = ContentSession::default();
        for reason in [None, Some("native.provider.workspace.readOnly")] {
            let snapshot = with_content(
                &mut session,
                root.path(),
                reason,
                request(json!({"operation":"snapshot","includeDeleted":true})),
                |_, _| unreachable!(),
            )
            .unwrap();
            assert_eq!(snapshot["snapshot"]["writable"], reason.is_none());
            assert_eq!(snapshot["snapshot"]["entries"][0]["path"], "note.md");
            let history = with_content(
                &mut session,
                root.path(),
                reason,
                request(json!({"operation":"history"})),
                |_, _| unreachable!(),
            )
            .unwrap();
            assert_eq!(history["history"], json!([]));
        }
        let denied = with_content(
            &mut session,
            root.path(),
            Some("native.provider.workspace.readOnly"),
            request(json!({"operation":"delete","path":"note.md"})),
            |_, _| unreachable!(),
        );
        assert_eq!(denied.unwrap_err(), "native.provider.workspace.readOnly");
        assert_eq!(std::fs::read_dir(marker).unwrap().count(), 0);
        assert_eq!(
            std::fs::read(root.path().join("note.md")).unwrap(),
            b"original"
        );
    }

    #[test]
    fn moves_and_reversals_claim_link_sources_and_directory_contents() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        std::fs::create_dir(root.join(".situate")).unwrap();
        std::fs::create_dir(root.join("notes")).unwrap();
        std::fs::write(root.join("notes/file.txt"), "report").unwrap();
        std::fs::write(root.join("index.md"), "[report](notes/file.txt)").unwrap();
        let rename = request(json!({"operation":"rename","path":"notes","destination":"docs"}));
        let paths = structural_paths(root, None, &rename).unwrap();
        assert_eq!(paths, ["docs", "index.md", "notes", "notes/file.txt"]);
        std::fs::write(root.join("another.markdown"), "[report](notes/file.txt)").unwrap();
        assert_ne!(paths, structural_paths(root, None, &rename).unwrap());
        let mut store = ContentStore::open(root).unwrap();
        store.move_entry("notes", "docs").unwrap();
        let revision = store.history().unwrap()[0].revision.clone();
        assert_eq!(
            std::fs::read_to_string(root.join("index.md")).unwrap(),
            "[report](docs/file.txt)"
        );
        let revert =
            request(json!({"operation":"revert","path":"docs/file.txt","revision":revision}));
        assert_eq!(
            structural_paths(root, Some(&store), &revert).unwrap(),
            [
                "another.markdown",
                "docs",
                "docs/file.txt",
                "index.md",
                "notes"
            ]
        );
    }

    #[test]
    fn nested_placeholders_block_unrelated_writes_without_hiding_readable_files() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        std::fs::create_dir(root.join(".situate")).unwrap();
        std::fs::create_dir(root.join("notes")).unwrap();
        std::fs::write(root.join("notes/.report.md.icloud"), "placeholder").unwrap();
        std::fs::write(root.join("read.md"), "original").unwrap();
        let mut session = ContentSession::default();
        let snapshot = with_content(
            &mut session,
            root,
            None,
            request(json!({"operation":"snapshot"})),
            |_, _| unreachable!(),
        )
        .unwrap();
        assert_eq!(
            snapshot["snapshot"]["reason"],
            "native.provider.folder.downloadRequired"
        );
        assert_eq!(
            snapshot["snapshot"]["entries"],
            json!([{"path":"notes","isDirectory":true},{"path":"read.md","isDirectory":false}])
        );
        let delete = request(json!({"operation":"delete","path":"read.md"}));
        assert_eq!(
            with_content(&mut session, root, None, delete, |_, _| unreachable!()).unwrap_err(),
            "native.provider.folder.downloadRequired"
        );
        assert!(!root.join(".situate/history.git").exists());
    }

    #[test]
    fn evicted_underscore_file_blocks_git_observation_but_not_explicit_discard() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        std::fs::create_dir(root.join(".situate")).unwrap();
        std::fs::create_dir(root.join("notes")).unwrap();
        std::fs::write(root.join("notes/_report.md"), "original").unwrap();
        let mut store = ContentStore::open(root).unwrap();
        store
            .stage_draft(&Draft {
                path: "other.md".into(),
                base: None,
                text: "draft".into(),
            })
            .unwrap();
        let head = store.history().unwrap()[0].revision.clone();
        let mut session = ContentSession {
            provider_store: Some(store),
            ..Default::default()
        };
        std::fs::rename(
            root.join("notes/_report.md"),
            root.join("notes/._report.md.icloud"),
        )
        .unwrap();
        let create = request(json!({"operation":"create","path":"new.md"}));
        assert_eq!(
            with_content(&mut session, root, None, create, |_, _| unreachable!()).unwrap_err(),
            "native.provider.folder.downloadRequired"
        );
        let discard = request(json!({"operation":"discard","path":"other.md"}));
        with_content(&mut session, root, None, discard, |_, _| unreachable!()).unwrap();
        let store = session.provider_store.unwrap();
        assert!(store.drafts().unwrap().is_empty());
        assert_eq!(store.history().unwrap()[0].revision, head);
    }

    #[cfg(unix)]
    #[test]
    fn provider_listing_preserves_readable_nonportable_names() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        std::fs::create_dir(root.join(".situate")).unwrap();
        std::fs::write(root.join("report. "), "original").unwrap();
        let snapshot = with_content(
            &mut ContentSession::default(),
            root,
            None,
            request(json!({"operation":"snapshot"})),
            |_, _| unreachable!(),
        )
        .unwrap();
        assert_eq!(snapshot["snapshot"]["entries"][0]["path"], "report. ");
        assert_eq!(read_local(root, "report. ").unwrap(), b"original");
        assert!(situate_core::content::validate_portable_path("report. ").is_err());
    }

    #[test]
    fn missing_parent_allows_draft_recovery_and_discard_without_usable_git() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        std::fs::create_dir(root.join(".situate")).unwrap();
        let path = "removed/note.md";
        let mut store = ContentStore::open(root).unwrap();
        let base = unrecorded_text(b"original".to_vec()).unwrap();
        assert!(matches!(
            store.save(path, &base, "draft").unwrap(),
            SaveOutcome::ExternalDeleted
        ));
        assert!(
            direct_paths(&request(
                json!({"operation":"stage","path":path,"text":"draft"})
            ))
            .is_empty()
        );
        let copy = request(
            json!({"operation":"create","path":path,"destination":"copy.md","text":"draft"}),
        );
        assert_eq!(direct_paths(&copy), ["copy.md"]);
        store.create_from_draft(path, "copy.md", "draft").unwrap();
        assert_eq!(std::fs::read(root.join("copy.md")).unwrap(), b"draft");
        drop(store);
        let head = root.join(".situate/history.git/HEAD");
        std::fs::write(&head, "damaged").unwrap();
        let discard = || request(json!({"operation":"discard","path":path}));
        assert!(direct_paths(&discard()).is_empty());
        let mut session = ContentSession::default();
        session.pending_paths.insert(path.into());
        let drafts = || situate_core::content::read_recovery_drafts(root).unwrap();
        assert!(
            with_content(
                &mut session,
                root,
                Some("native.provider.workspace.readOnly"),
                discard(),
                |_, _| unreachable!()
            )
            .is_err()
        );
        assert_eq!(drafts()[0].text, "draft");
        with_content(&mut session, root, None, discard(), |_, _| unreachable!()).unwrap();
        assert!(drafts().is_empty() && session.pending_paths.is_empty());
        assert_eq!(std::fs::read(head).unwrap(), b"damaged");
    }

    #[test]
    fn missing_provider_history_does_not_replace_recoverable_state() {
        let root = tempfile::tempdir().unwrap();
        let marker = root.path().join(".situate");
        std::fs::create_dir_all(marker.join("drafts")).unwrap();
        let mut session = ContentSession::default();
        let snapshot = with_content(
            &mut session,
            root.path(),
            None,
            request(json!({"operation":"snapshot"})),
            |_, _| unreachable!(),
        )
        .unwrap();
        assert_eq!(snapshot["snapshot"]["writable"], false);
        let create = request(json!({"operation":"create","path":"new.md"}));
        assert!(
            with_content(
                &mut session,
                root.path(),
                None,
                create,
                |_, _| unreachable!()
            )
            .is_err()
        );
        assert!(!marker.join("history.git").exists());
    }

    #[test]
    fn provider_edits_retain_conflicts_and_reopen_anchored_history_without_observing_reads() {
        let root = tempfile::tempdir().unwrap();
        let marker = root.path().join(".situate");
        std::fs::create_dir(&marker).unwrap();
        let file = root.path().join("note.md");
        std::fs::write(&file, "original").unwrap();
        let mut session = ContentSession::default();
        let read = request(json!({"operation":"read","path":"note.md"}));
        let base = with_content(&mut session, root.path(), None, read, |content, _| {
            assert!(content.store.is_none());
            Ok(json!(unrecorded_text(read_local(
                content.root.as_ref().unwrap(),
                "note.md"
            )?)?))
        })
        .unwrap();
        assert_eq!(std::fs::read_dir(&marker).unwrap().count(), 0);
        std::fs::write(&file, "competing").unwrap();
        let save = request(json!({"operation":"save","path":"note.md","base":base,"text":"mine"}));
        let token = with_content(&mut session, root.path(), None, save, |content, req| {
            let store = content.store.as_mut().unwrap();
            let SaveOutcome::Conflict { review_token, .. } = store
                .save("note.md", req.base.as_ref().unwrap(), "mine")
                .unwrap()
            else {
                panic!("competing edit lost")
            };
            Ok(json!(review_token))
        })
        .unwrap();
        assert!(session.store.is_none() && session.root.is_none());
        assert_eq!(std::fs::read(&file).unwrap(), b"competing");
        assert_eq!(
            situate_core::content::read_recovery_drafts(root.path()).unwrap()[0].text,
            "mine"
        );
        let rename =
            request(json!({"operation":"rename","path":"note.md","destination":"moved.md"}));
        let reference = with_content(&mut session, root.path(), None, rename, |content, _| {
            let store = content.store.as_mut().unwrap();
            assert!(matches!(
                store
                    .resolve(token.as_str().unwrap(), VersionChoice::Editor)
                    .unwrap(),
                SaveOutcome::Saved { .. }
            ));
            let reference = store
                .capture_reference("ios:/Garden", "note.md", None)
                .unwrap();
            store.move_entry("note.md", "moved.md").unwrap();
            Ok(json!(reference))
        })
        .unwrap();
        drop(session);
        let mut reopened = ContentSession::default();
        let resolve = request(json!({"operation":"resolveReference","reference":reference}));
        with_content(&mut reopened, root.path(), None, resolve, |content, req| {
            let store = content.store.as_ref().unwrap();
            let (_, path, version) = store
                .resolve_reference(req.reference.as_ref().unwrap())
                .unwrap()
                .unwrap();
            assert_eq!(path, "moved.md");
            assert_eq!(version.text, "mine");
            assert!(store.history().unwrap().len() > 1);
            Ok(Value::Null)
        })
        .unwrap();
        assert!(reopened.provider_store.is_none());
    }
}
