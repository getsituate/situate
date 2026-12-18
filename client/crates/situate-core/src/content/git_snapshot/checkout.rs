use super::*;
use crate::{
    durable_storage::{SyncBatch, rename_noreplace, sync_directory},
    sync_git_snapshot::ValidatedGitHistory,
};
use std::os::unix::fs::PermissionsExt;

pub(crate) fn require_staging_space(dir: &Dir, bytes: u64) -> io::Result<()> {
    use std::os::fd::AsRawFd;
    let mut stat = std::mem::MaybeUninit::<libc::statfs>::uninit();
    // SAFETY: the directory stays open and fstatfs initializes stat on success.
    if unsafe { libc::fstatfs(dir.as_raw_fd(), stat.as_mut_ptr()) } != 0 {
        return Err(io::Error::last_os_error());
    }
    let stat = unsafe { stat.assume_init() };
    let available = stat.f_bavail.saturating_mul(u64::from(stat.f_bsize));
    if bytes > available {
        return Err(io::ErrorKind::StorageFull.into());
    }
    Ok(())
}

pub(crate) fn restore_history(
    history: ValidatedGitHistory,
    root: &Dir,
    marker: &Dir,
    marker_name: &str,
) -> Result<()> {
    let path = history.path();
    let source = Dir::open_ambient_dir(path, ambient_authority())?;
    {
        let repo = Repository::open_bare(path)?;
        let roots = read_roots(&repo, &source)?;
        if &roots != history.roots() {
            return Err(invalid());
        }
        let tree = repo.find_commit(roots.active)?.tree()?;
        require_staging_space(root, validate_active_tree_size(&repo, &tree)?)?;
        let mut batch = SyncBatch::default();
        let mut remaining = CheckoutBudget::default();
        check_out(&repo, &tree, root, Some(marker), &mut remaining, &mut batch)?;
        batch.finish()?;
        match_working_tree(
            root,
            Some(&tree),
            &repo,
            TreeLocation::Root(marker_name),
            None,
        )?;
    }
    sync_tree(&source)?;
    let (parent, name) = path
        .parent()
        .zip(path.file_name().and_then(|name| name.to_str()))
        .ok_or_else(invalid)?;
    let parent = Dir::open_ambient_dir(parent, ambient_authority())?;
    rename_noreplace(&parent, name, marker, "history.git")?;
    sync_directory(&parent)?;
    Ok(())
}

fn check_out(
    repo: &Repository,
    tree: &Tree<'_>,
    destination: &Dir,
    marker: Option<&Dir>,
    remaining: &mut CheckoutBudget,
    batch: &mut SyncBatch,
) -> Result<()> {
    for entry in tree.iter() {
        let name = entry.name()?;
        match entry.filemode_raw() {
            0o040000 => {
                let directory = if name == ".situate" {
                    marker.ok_or_else(invalid)?.try_clone()?
                } else {
                    destination.create_dir(name)?;
                    child_dir(destination, name)?
                };
                check_out(
                    repo,
                    &repo.find_tree(entry.id())?,
                    &directory,
                    None,
                    remaining,
                    batch,
                )?;
            }
            mode @ (0o100644 | 0o100755) => {
                let database = repo.odb()?;
                let (size, kind) = database.read_header(entry.id())?;
                remaining.charge(entry.id(), size, kind)?;
                let blob = database.read(entry.id())?;
                if blob.kind() != kind || blob.data().len() != size {
                    return Err(invalid());
                }
                let mut options = OpenOptions::new();
                options
                    .write(true)
                    .create_new(true)
                    .follow(FollowSymlinks::No);
                situate_host::fs::private_file_options(&mut options);
                let mut file = destination.open_with(name, &options)?.into_std();
                file.write_all(blob.data())?;
                file.set_permissions(std::fs::Permissions::from_mode(if mode == 0o100755 {
                    0o700
                } else {
                    0o600
                }))?;
                batch.sync_file(file)?;
            }
            _ => return Err(invalid()),
        }
    }
    batch.sync_directory(destination)?;
    Ok(())
}

#[cfg(test)]
#[test]
fn distinct_blobs_restore_and_verify_across_windows() {
    let source = tempfile::tempdir().unwrap();
    let repo = Repository::init_bare(source.path()).unwrap();
    let mut builder = repo.treebuilder(None).unwrap();
    let mut data = vec![0; 16 << 20];
    for index in 0..17 {
        data[0] = index;
        builder
            .insert(format!("file-{index}"), repo.blob(&data).unwrap(), 0o100644)
            .unwrap();
    }
    let tree = repo.find_tree(builder.write().unwrap()).unwrap();
    let target = tempfile::tempdir().unwrap();
    let dir = Dir::open_ambient_dir(target.path(), ambient_authority()).unwrap();
    let bytes = validate_active_tree_size(&repo, &tree).unwrap();
    assert_eq!(bytes, 272 << 20);
    require_staging_space(&dir, bytes).unwrap();
    let mut batch = SyncBatch::default();
    check_out(
        &repo,
        &tree,
        &dir,
        None,
        &mut CheckoutBudget::default(),
        &mut batch,
    )
    .unwrap();
    batch.finish().unwrap();
    match_working_tree(&dir, Some(&tree), &repo, TreeLocation::Content, None).unwrap();
    assert_eq!(dir.read("file-16").unwrap()[0], 16);
}

#[cfg(test)]
#[test]
fn writing_tree_charges_reused_blobs_and_does_not_replace_existing_files() {
    let source = tempfile::tempdir().unwrap();
    let repo = Repository::init_bare(source.path()).unwrap();
    let blob = repo.blob(b"12345").unwrap();
    let mut builder = repo.treebuilder(None).unwrap();
    for name in ["a", "b"] {
        builder.insert(name, blob, 0o100644).unwrap();
    }
    let tree = repo.find_tree(builder.write().unwrap()).unwrap();
    let target = tempfile::tempdir().unwrap();
    let dir = Dir::open_ambient_dir(target.path(), ambient_authority()).unwrap();
    let write = |budget| {
        check_out(
            &repo,
            &tree,
            &dir,
            None,
            &mut CheckoutBudget {
                expanded: MAX_EXPANDED_BYTES - budget,
                ..Default::default()
            },
            &mut SyncBatch::default(),
        )
    };
    assert!(
        matches!(write(9), Err(ContentError::Io(e)) if e.kind() == io::ErrorKind::FileTooLarge)
    );
    assert_eq!(dir.read("a").unwrap(), b"12345");
    assert!(!dir.try_exists("b").unwrap());
    dir.write("a", b"prior").unwrap();
    assert!(
        matches!(write(10), Err(ContentError::Io(e)) if e.kind() == io::ErrorKind::AlreadyExists)
    );
    assert_eq!(dir.read("a").unwrap(), b"prior");
    assert!(!dir.try_exists("b").unwrap());
    builder.insert("link", blob, 0o120000).unwrap();
    dir.remove_file("a").unwrap();
    let tree = repo.find_tree(builder.write().unwrap()).unwrap();
    assert!(
        check_out(
            &repo,
            &tree,
            &dir,
            None,
            &mut CheckoutBudget::default(),
            &mut SyncBatch::default()
        )
        .is_err()
    );
    assert!(dir.symlink_metadata("link").is_err());
}
