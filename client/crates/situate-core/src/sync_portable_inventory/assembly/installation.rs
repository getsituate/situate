use super::*;
use crate::{
    durable_storage::SyncBatch,
    sync_pin::{Pin, PinScope, PinStore},
};
use std::{io::Write, os::fd::AsRawFd, path::Component, time::UNIX_EPOCH};

const RECEIPT: &str = "install-v1.json";
const DRAFTS: &str = "file-drafts";
const ACTIVATION: &str = "plugin-activation";
const RECEIPT_LIMIT: u64 = 16 * 1024;

#[derive(Debug)]
pub enum InstallError {
    Storage(io::Error),
    PinChanged,
    Pending,
    /// A workspace may already be visible. Reconcile without replacing it.
    PublicationUnconfirmed(io::Error),
}

impl From<io::Error> for InstallError {
    fn from(error: io::Error) -> Self {
        Self::Storage(error)
    }
}

#[derive(Debug)]
pub struct InstalledWorkspace {
    pub path: PathBuf,
    pub recovery_root: PathBuf,
}

/// The independently selected canonical parent and a single new folder name.
/// Selection identifies the parent, but does not reserve anything in it.
pub struct NewWorkspaceFolder {
    parent: PathBuf,
    name: String,
    directory: Dir,
}

impl NewWorkspaceFolder {
    pub fn select(parent: &Path, name: &str) -> io::Result<Self> {
        crate::workspaces::validate_name(name).map_err(invalid_input)?;
        if [MARKER, ".git", "HEAD", STAGING]
            .iter()
            .any(|reserved| reserved.eq_ignore_ascii_case(name))
        {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        Ok(Self {
            directory: verified_parent(parent, None)?,
            parent: parent.to_owned(),
            name: name.to_owned(),
        })
    }

    fn verify(&self, reservation: &WorkspaceReservation) -> io::Result<()> {
        let app_data = open_root(&reservation.app_data)?;
        let namespace = app_data.open_dir_nofollow(STAGING)?;
        let current = verified_parent(&self.parent, Some(&identity(&app_data)?))?;
        if identity(&namespace)? != identity(&reservation.parent)?
            || identity(&self.directory)? != identity(&current)?
        {
            return Err(invalid("Workspace installation parent changed"));
        }
        host::check_directory_write(&self.directory)
    }
}

#[derive(Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
struct DirectoryId {
    device: u64,
    inode: u64,
    created: (u64, u32),
}

impl DirectoryId {
    fn read(dir: &Dir) -> io::Result<Self> {
        let metadata = dir.try_clone()?.into_std_file().metadata()?;
        let created = metadata
            .created()?
            .duration_since(UNIX_EPOCH)
            .map_err(io::Error::other)?;
        Ok(Self {
            device: metadata.dev(),
            inode: metadata.ino(),
            created: (created.as_secs(), created.subsec_nanos()),
        })
    }
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Receipt {
    pin: Vec<u8>,
    parent: PathBuf,
    name: String,
    parent_id: DirectoryId,
    workspace_id: DirectoryId,
    marker_id: DirectoryId,
    drafts_id: DirectoryId,
    activation_id: Option<DirectoryId>,
}

impl CompleteWorkspace {
    /// `expected` must be the authenticated pin for this assembled revision.
    /// Installs without opening or registering the workspace. Requires a local
    /// destination on the staging filesystem; never falls back to copying.
    pub fn install(
        mut self,
        target: &NewWorkspaceFolder,
        expected: &Pin,
    ) -> std::result::Result<InstalledWorkspace, InstallError> {
        require_install_pin(expected)?;
        let reservation = &mut self.reservation;
        let bundle = bundle_name(expected.scope);
        target.verify(reservation)?;
        require_absent(&target.directory, &target.name)?;
        match require_absent(&reservation.parent, &bundle) {
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
                return Err(InstallError::Pending);
            }
            result => result?,
        }
        let pending = reservation.parent.open_dir_nofollow(PENDING)?;
        let root = pending.open_dir_nofollow(WORKSPACE)?;
        let marker = root.open_dir_nofollow(UNPUBLISHED_MARKER)?;
        let parent_id = DirectoryId::read(&target.directory)?;
        let workspace_id = DirectoryId::read(&root)?;
        if workspace_id.device != parent_id.device {
            return Err(io::Error::from(io::ErrorKind::CrossesDevices).into());
        }
        let plugins = open_root(self.plugins.path())?;
        let activation_id = match optional_directory(&plugins, "activation")? {
            Some(activation) => {
                rename_noreplace(&plugins, "activation", &pending, ACTIVATION)?;
                Some(DirectoryId::read(&activation)?)
            }
            None => None,
        };
        let drafts = self.drafts.recovery_root();
        let draft_name = drafts
            .file_name()
            .and_then(|name| name.to_str())
            .ok_or_else(|| invalid("Invalid draft recovery directory"))?;
        rename_noreplace(&pending, draft_name, &pending, DRAFTS)?;
        let drafts_id = DirectoryId::read(&pending.open_dir_nofollow(DRAFTS)?)?;
        drop(self.plugins);
        drop(self.drafts);
        let receipt = Receipt {
            pin: expected.encode()?,
            parent: target.parent.clone(),
            name: target.name.clone(),
            parent_id,
            workspace_id,
            marker_id: DirectoryId::read(&marker)?,
            drafts_id,
            activation_id,
        };
        host::publish_workspace_marker(&root, UNPUBLISHED_MARKER, &marker)?;
        let mut options = OpenOptions::new();
        host::private_file_options(
            options
                .write(true)
                .create_new(true)
                .follow(FollowSymlinks::No),
        );
        let bytes = serde_json::to_vec(&receipt).map_err(io::Error::other)?;
        if bytes.len() as u64 > RECEIPT_LIMIT {
            return Err(invalid("Installation receipt exceeds byte limit").into());
        }
        pending.open_with(RECEIPT, &options)?.write_all(&bytes)?;
        let mut batch = SyncBatch::default();
        content::sync_tree_in_batch(&pending, &mut batch).map_err(io::Error::other)?;
        batch.finish()?;

        let pins = PinStore::open(&reservation.app_data, expected.scope)?;
        pins.with_stable_pin(|current| {
            if current != *expected {
                return Err(InstallError::PinChanged);
            }
            target.verify(reservation)?;
            require_absent(&target.directory, &target.name)?;
            if identity(&pending)? != identity(&reservation.parent.open_dir_nofollow(PENDING)?)? {
                return Err(invalid("Reconstruction slot changed").into());
            }
            rename_noreplace(&reservation.parent, PENDING, &reservation.parent, &bundle)?;
            reservation.cleanup_pending = false;
            finish(reservation, &bundle, &pending, &receipt, target, true)
        })
    }
}

/// Reconcile a previously prepared install at the same explicitly selected
/// destination. An already published tree can be confirmed after pin advances;
/// an unpublished tree can only be installed at the exact original pin.
/// An unrelated or missing destination is never treated as proof of publication.
pub fn recover_installation(
    app_data: &Path,
    scope: PinScope,
    target: &NewWorkspaceFolder,
) -> std::result::Result<InstalledWorkspace, InstallError> {
    let reservation = WorkspaceReservation::reserve(app_data)?;
    target.verify(&reservation)?;
    let bundle = bundle_name(scope);
    let pending = reservation.parent.open_dir_nofollow(&bundle)?;
    require_private_directory(&pending.try_clone()?.into_std_file().metadata()?)?;
    let file = host::history_file_for_sync(&pending, RECEIPT.as_ref())?;
    let metadata = file.metadata()?;
    if !metadata.is_file()
        || metadata.mode() & 0o077 != 0
        || metadata.uid() != unsafe { libc::geteuid() }
        || metadata.nlink() != 1
        || metadata.len() > RECEIPT_LIMIT
    {
        return Err(invalid("Invalid installation receipt").into());
    }
    let mut bytes = Vec::new();
    file.take(RECEIPT_LIMIT + 1).read_to_end(&mut bytes)?;
    let receipt: Receipt = serde_json::from_slice(&bytes).map_err(io::Error::other)?;
    let original = Pin::decode(scope, &receipt.pin)?;
    require_install_pin(&original)?;
    if receipt.parent != target.parent
        || receipt.name != target.name
        || receipt.parent_id != DirectoryId::read(&target.directory)?
    {
        return Err(invalid("Installation destination does not match the receipt").into());
    }
    PinStore::open(&reservation.app_data, scope)?.with_stable_pin(|current| {
        if current.genesis_key != original.genesis_key
            || current.counter < original.counter
            || (current.counter == original.counter && current != original)
        {
            return Err(InstallError::PinChanged);
        }
        finish(
            &reservation,
            &bundle,
            &pending,
            &receipt,
            target,
            current == original,
        )
    })
}

fn finish(
    reservation: &WorkspaceReservation,
    bundle: &str,
    pending: &Dir,
    receipt: &Receipt,
    target: &NewWorkspaceFolder,
    may_publish: bool,
) -> std::result::Result<InstalledWorkspace, InstallError> {
    let verify_parent_and_bundle = || {
        target.verify(reservation)?;
        if identity(pending)? != identity(&reservation.parent.open_dir_nofollow(bundle)?)? {
            return Err(invalid("Installation bundle changed"));
        }
        Ok(())
    };
    verify_parent_and_bundle()?;
    if DirectoryId::read(&pending.open_dir_nofollow(DRAFTS)?)? != receipt.drafts_id
        || optional_directory(pending, ACTIVATION)?
            .as_ref()
            .map(DirectoryId::read)
            .transpose()?
            != receipt.activation_id
    {
        return Err(invalid("Detached recovery directory changed").into());
    }
    match pending.open_dir_nofollow(WORKSPACE) {
        Ok(root) => {
            if !may_publish {
                return Err(InstallError::PinChanged);
            }
            verify_workspace(&root, receipt)?;
            // Commit the recovery bundle and evidence before the workspace can appear.
            flush_directories(&[pending, &reservation.parent])?;
            verify_parent_and_bundle()?;
            rename_noreplace(pending, WORKSPACE, &target.directory, &target.name)
                .map_err(InstallError::PublicationUnconfirmed)?;
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => return Err(error.into()),
    }
    let confirm = || {
        verify_workspace(&target.directory.open_dir_nofollow(&target.name)?, receipt)?;
        flush_directories(&[&target.directory, pending, &reservation.parent])?;
        verify_parent_and_bundle()?;
        verify_workspace(&target.directory.open_dir_nofollow(&target.name)?, receipt)
    };
    confirm().map_err(InstallError::PublicationUnconfirmed)?;
    Ok(InstalledWorkspace {
        path: target.parent.join(&target.name),
        recovery_root: reservation.app_data.join(STAGING).join(bundle),
    })
}

fn verify_workspace(root: &Dir, receipt: &Receipt) -> io::Result<()> {
    require_private_directory(&root.try_clone()?.into_std_file().metadata()?)?;
    if DirectoryId::read(root)? != receipt.workspace_id
        || DirectoryId::read(&root.open_dir_nofollow(MARKER)?)? != receipt.marker_id
    {
        return Err(invalid("Installation workspace identity does not match"));
    }
    Ok(())
}

fn require_install_pin(pin: &Pin) -> io::Result<()> {
    if pin.head_revision.is_none() || pin.key_ref.is_none() {
        return Err(invalid(
            "Missing published revision or content key reference",
        ));
    }
    Ok(())
}

fn bundle_name(scope: PinScope) -> String {
    format!("install-{}", scope.binding)
}

fn flush_directories(dirs: &[&Dir]) -> io::Result<()> {
    let mut batch = SyncBatch::default();
    for dir in dirs {
        batch.sync_directory(dir)?;
    }
    batch.finish()
}

fn optional_directory(dir: &Dir, name: &str) -> io::Result<Option<Dir>> {
    match dir.open_dir_nofollow(name) {
        Ok(child) => Ok(Some(child)),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

fn require_absent(dir: &Dir, name: &str) -> io::Result<()> {
    match dir.symlink_metadata(name) {
        Ok(_) => Err(io::ErrorKind::AlreadyExists.into()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error),
    }
}

fn verified_parent(path: &Path, excluded: Option<&same_file::Handle>) -> io::Result<Dir> {
    let mut components = path.components();
    if components.next() != Some(Component::RootDir) || path.to_str().is_none() {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    let mut dir = durable_storage::open_sync_storage_parent(Path::new("/"))?;
    let uid = unsafe { libc::geteuid() };
    for component in components {
        let Component::Normal(name) = component else {
            return Err(io::ErrorKind::InvalidInput.into());
        };
        dir = dir.open_dir_nofollow(name)?;
        let file = dir.try_clone()?.into_std_file();
        let metadata = file.metadata()?;
        if (metadata.uid() != uid && metadata.uid() != 0)
            || metadata.mode() & 0o022 != 0
            || has_acl_grant(&file)?
        {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        if let Some(excluded) = excluded
            && &identity(&dir)? == excluded
        {
            return Err(invalid(
                "Workspace destination is inside application storage",
            ));
        }
        for control in [MARKER, ".git", "HEAD", PRIVATE_STAGE] {
            require_absent(&dir, control)?;
        }
    }
    let file = dir.try_clone()?.into_std_file();
    if file.metadata()?.uid() != uid {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    let mut stat = std::mem::MaybeUninit::<libc::statfs>::uninit();
    if unsafe { libc::fstatfs(file.as_raw_fd(), stat.as_mut_ptr()) } != 0 {
        return Err(io::Error::last_os_error());
    }
    let flags = unsafe { stat.assume_init() }.f_flags;
    if flags & (libc::MNT_LOCAL | libc::MNT_IGNORE_OWNERSHIP) as u32 != libc::MNT_LOCAL as u32 {
        return Err(io::ErrorKind::Unsupported.into());
    }
    Ok(dir)
}

fn has_acl_grant(file: &File) -> io::Result<bool> {
    use std::{ffi::c_void, ptr::null_mut};

    const ACL_TYPE_EXTENDED: libc::c_int = 0x100;
    const ACL_FIRST_ENTRY: libc::c_int = 0;
    const ACL_NEXT_ENTRY: libc::c_int = -1;
    const ACL_EXTENDED_DENY: libc::c_int = 2;
    unsafe extern "C" {
        fn acl_get_fd_np(fd: libc::c_int, kind: libc::c_int) -> *mut c_void;
        fn acl_get_entry(acl: *mut c_void, id: libc::c_int, entry: *mut *mut c_void)
        -> libc::c_int;
        fn acl_get_tag_type(entry: *mut c_void, tag: *mut libc::c_int) -> libc::c_int;
        fn acl_free(acl: *mut c_void) -> libc::c_int;
    }
    let acl = unsafe { acl_get_fd_np(file.as_raw_fd(), ACL_TYPE_EXTENDED) };
    if acl.is_null() {
        let error = io::Error::last_os_error();
        return match error.raw_os_error() {
            Some(libc::ENOENT | libc::ENOTSUP) => Ok(false),
            _ => Err(error),
        };
    }
    let result = (|| {
        let mut id = ACL_FIRST_ENTRY;
        loop {
            let mut entry = null_mut();
            if unsafe { acl_get_entry(acl, id, &mut entry) } != 0 {
                let error = io::Error::last_os_error();
                // Darwin returns EINVAL at the end of a valid ACL.
                return if error.raw_os_error() == Some(libc::EINVAL) {
                    Ok(false)
                } else {
                    Err(error)
                };
            }
            let mut tag = 0;
            if unsafe { acl_get_tag_type(entry, &mut tag) } != 0 {
                return Err(io::Error::last_os_error());
            }
            if tag != ACL_EXTENDED_DENY {
                return Ok(true);
            }
            id = ACL_NEXT_ENTRY;
        }
    })();
    unsafe { acl_free(acl) };
    result
}

fn invalid_input(message: String) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, message)
}
