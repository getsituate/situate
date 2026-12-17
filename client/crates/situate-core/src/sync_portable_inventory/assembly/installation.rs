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
    NoPreparedInstallation,
    DestinationMismatch,
    Pending,
    /// The atomic rename found an existing destination and did not publish.
    DestinationOccupied,
    /// A workspace may already be visible. Reconcile without replacing it.
    PublicationUnconfirmed(io::Error),
    /// The private move succeeded, but its durability was not confirmed.
    RetirementUnconfirmed {
        recovery_root: PathBuf,
        error: io::Error,
    },
}

impl From<io::Error> for InstallError {
    fn from(error: io::Error) -> Self {
        Self::Storage(error)
    }
}

pub struct InstalledWorkspace {
    path: PathBuf,
    recovery_root: PathBuf,
    app_data: PathBuf,
    app_root: Dir,
    target: NewWorkspaceFolder,
    root: Dir,
    marker: Dir,
    pin: Pin,
}

pub struct InstalledAdmission<'a> {
    installation: &'a InstalledWorkspace,
    namespace: &'a NamespaceLease,
}

impl InstalledWorkspace {
    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn recovery_root(&self) -> &Path {
        &self.recovery_root
    }

    pub fn pin(&self) -> &Pin {
        &self.pin
    }

    pub fn with_admission<T>(
        &self,
        admit: impl FnOnce(&InstalledAdmission<'_>) -> T,
    ) -> std::result::Result<T, InstallError> {
        self.with_authenticated_admission(&self.pin, admit)
    }

    /// The caller must authenticate `authorized` and, if it differs from the
    /// receipt's pin, verify that the signed log contains the receipt checkpoint.
    /// Admission still describes the original installation, not that newer pin.
    pub fn with_authenticated_admission<T>(
        &self,
        authorized: &Pin,
        admit: impl FnOnce(&InstalledAdmission<'_>) -> T,
    ) -> std::result::Result<T, InstallError> {
        let namespace = NamespaceLease::acquire(&self.app_data, false)?;
        if identity(&namespace.app_root)? != identity(&self.app_root)? {
            return Err(invalid("Application data directory changed").into());
        }
        let bundle = bundle_name(self.pin.scope);
        let (pending, receipt, original) = read_bundle(&namespace, &bundle, self.pin.scope)?;
        if original != self.pin
            || authorized.scope != original.scope
            || authorized.genesis_key != original.genesis_key
            || authorized.epoch != original.epoch
            || authorized.key_ref != original.key_ref
            || authorized.recovery_generation < original.recovery_generation
            || authorized.head_revision.is_none()
            || (*authorized != original && authorized.counter <= original.counter)
        {
            return Err(InstallError::PinChanged);
        }
        PinStore::open_in(&namespace.app_root, self.pin.scope)?.with_stable_pin(|current| {
            if current != *authorized {
                return Err(InstallError::PinChanged);
            }
            verify_child(&namespace.dir, &bundle, &pending)?;
            verify_detached(&pending, &receipt)?;
            if optional_directory(&pending, WORKSPACE)?.is_some()
                || receipt.parent != self.target.parent
                || receipt.name != self.target.name
                || receipt.parent_id != DirectoryId::read(&self.target.directory)?
            {
                return Err(
                    invalid("Installation receipt does not match the held destination").into(),
                );
            }
            verify_workspace(&self.root, &receipt)?;
            let admission = InstalledAdmission {
                installation: self,
                namespace: &namespace,
            };
            admission.verify()?;
            Ok(admit(&admission))
        })
    }
}

impl InstalledAdmission<'_> {
    pub fn app_data_root(&self) -> &Dir {
        &self.namespace.app_root
    }
    pub fn pin(&self) -> &Pin {
        &self.installation.pin
    }
    pub fn path(&self) -> &Path {
        &self.installation.path
    }

    pub fn location(&self) -> std::result::Result<crate::workspaces::Location, String> {
        crate::workspaces::location_at(self.path())
    }
    pub fn root(&self) -> &Dir {
        &self.installation.root
    }
    pub fn marker(&self) -> &Dir {
        &self.installation.marker
    }

    pub fn workspace_identity(&self) -> io::Result<String> {
        crate::workspace_identity::read_marker(self.marker())?
            .ok_or_else(|| invalid("Workspace identity is missing"))
    }

    pub fn verify(&self) -> io::Result<()> {
        let installed = self.installation;
        installed.target.verify(self.namespace)?;
        verify_child(
            &installed.target.directory,
            &installed.target.name,
            self.root(),
        )?;
        verify_child(self.root(), MARKER, self.marker())
    }
}

/// The independently selected canonical parent and a single new folder name.
/// Selection identifies the parent, but does not reserve anything in it.
#[derive(Debug)]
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

    fn verify(&self, namespace: &NamespaceLease) -> io::Result<()> {
        namespace.verify()?;
        let current = verified_parent(&self.parent, Some(&identity(&namespace.app_root)?))?;
        if identity(&self.directory)? != identity(&current)? {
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
        reservation.verify()?;
        target.verify(&reservation.namespace)?;
        match require_absent(&reservation.namespace.dir, &bundle) {
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
                return Err(InstallError::Pending);
            }
            result => result?,
        }
        let pending = &reservation.pending;
        let root = reservation.workspace.as_ref().unwrap();
        let marker = reservation.marker.as_ref().unwrap();
        let parent_id = DirectoryId::read(&target.directory)?;
        let workspace_id = DirectoryId::read(root)?;
        if workspace_id.device != parent_id.device {
            return Err(io::Error::from(io::ErrorKind::CrossesDevices).into());
        }
        let plugins = pending.open_dir_nofollow(reservation.child_name(self.plugins.path())?)?;
        let activation_id = match optional_directory(&plugins, "activation")? {
            Some(activation) => {
                rename_noreplace(&plugins, "activation", pending, ACTIVATION)?;
                Some(DirectoryId::read(&activation)?)
            }
            None => None,
        };
        let draft_name = reservation.child_name(self.drafts.recovery_root())?;
        let drafts = pending.open_dir_nofollow(draft_name)?;
        rename_noreplace(pending, draft_name, pending, DRAFTS)?;
        let drafts_id = DirectoryId::read(&drafts)?;
        reservation.verify()?;
        plugins.remove_open_dir_all()?;
        let receipt = Receipt {
            pin: expected.encode()?,
            parent: target.parent.clone(),
            name: target.name.clone(),
            parent_id,
            workspace_id,
            marker_id: DirectoryId::read(marker)?,
            drafts_id,
            activation_id,
        };
        reservation.verify()?;
        host::publish_workspace_marker(root, UNPUBLISHED_MARKER, marker)?;
        reservation.marker_name = MARKER;
        reservation.verify()?;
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
        content::sync_tree_in_batch(pending, &mut batch).map_err(io::Error::other)?;
        batch.finish()?;

        reservation.verify()?;
        let namespace = &reservation.namespace;
        rename_noreplace(&namespace.dir, &reservation.name, &namespace.dir, &bundle)?;
        reservation.cleanup_pending = false;
        flush_directories(&[&namespace.dir])?;
        PinStore::open_in(&namespace.app_root, expected.scope)?.with_stable_pin(|current| {
            finish(
                namespace,
                &bundle,
                pending,
                &receipt,
                target,
                expected,
                current == *expected,
            )
        })
    }
}

/// The first receive binding also identifies the device grant. Later downloads
/// have independent pins and install receipts. Only the restore chooser follows
/// this pointer; an open workspace always uses its own binding.
#[derive(Clone, Copy, Eq, PartialEq)]
pub struct DownloadBinding {
    pub scope: PinScope,
    pub previous: Option<uuid::Uuid>,
}

pub fn current_download(app_data: &Path, first: PinScope) -> io::Result<DownloadBinding> {
    match NamespaceLease::acquire_if_present(app_data, false)? {
        None => Ok(DownloadBinding {
            scope: first,
            previous: None,
        }),
        Some(namespace) => read_download(&namespace, first),
    }
}

fn read_download(namespace: &NamespaceLease, first: PinScope) -> io::Result<DownloadBinding> {
    let name = format!("download-{}", first.binding);
    let mut file = match host::history_file_for_sync(&namespace.dir, name.as_ref()) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            return Ok(DownloadBinding {
                scope: first,
                previous: None,
            });
        }
        result => result?,
    };
    let metadata = file.metadata()?;
    if !metadata.is_file()
        || metadata.mode() & 0o077 != 0
        || metadata.uid() != unsafe { libc::geteuid() }
        || metadata.nlink() != 1
        || metadata.len() != 48
    {
        return Err(invalid("Invalid download reference"));
    }
    let mut bytes = [0; 48];
    file.read_exact(&mut bytes)?;
    let previous = uuid::Uuid::from_slice(&bytes[16..32]).map_err(io::Error::other)?;
    let binding = uuid::Uuid::from_slice(&bytes[32..]).map_err(io::Error::other)?;
    if bytes[..16] != first.binding.as_bytes()[..]
        || binding == first.binding
        || binding.is_nil()
        || previous.is_nil()
        || previous == binding
    {
        return Err(invalid("Invalid download binding"));
    }
    flush_directories(&[&namespace.dir])?;
    Ok(DownloadBinding {
        scope: PinScope { binding, ..first },
        previous: Some(previous),
    })
}

impl InstalledAdmission<'_> {
    /// Select a separately secured binding only while the reviewed installation
    /// and its pinned checkpoint are held. No existing receipt is replaced.
    pub fn select_download(&self, first: PinScope, next: PinScope) -> io::Result<()> {
        self.verify()?;
        let original = self.pin().scope;
        if original != read_download(self.namespace, first)?.scope
            || next
                != (PinScope {
                    binding: next.binding,
                    ..first
                })
            || next.binding == original.binding
            || next.binding == first.binding
        {
            return Err(invalid("Download selection changed"));
        }
        let next_pin = PinStore::open_in(self.app_data_root(), next)?.try_load_preserved()?;
        require_install_pin(&next_pin)?;
        if next_pin.genesis_key != self.pin().genesis_key
            || next_pin.epoch != self.pin().epoch
            || next_pin.counter < self.pin().counter
        {
            return Err(invalid("Download checkpoint changed"));
        }
        let dir = &self.namespace.dir;
        let stage = format!(".download-{}", uuid::Uuid::new_v4());
        let mut options = OpenOptions::new();
        host::private_file_options(
            options
                .write(true)
                .create_new(true)
                .follow(FollowSymlinks::No),
        );
        let mut file = dir.open_with(&stage, &options)?;
        file.write_all(first.binding.as_bytes())?;
        file.write_all(original.binding.as_bytes())?;
        file.write_all(next.binding.as_bytes())?;
        let mut batch = SyncBatch::default();
        batch.sync_file(file.into_std())?;
        batch.finish()?;
        self.verify()?;
        dir.rename(&stage, dir, format!("download-{}", first.binding))?;
        flush_directories(&[dir])?;
        self.namespace.verify()
    }
}

/// Inspect a published tree without ever publishing a staged workspace.
/// The caller must separately establish whether registration finished.
pub fn published_installation(
    app_data: &Path,
    scope: PinScope,
) -> std::result::Result<Option<InstalledWorkspace>, InstallError> {
    let Some(namespace) = NamespaceLease::acquire_if_present(app_data, false)? else {
        return Ok(None);
    };
    let bundle = bundle_name(scope);
    let (pending, receipt, original) = match read_bundle(&namespace, &bundle, scope) {
        Err(InstallError::NoPreparedInstallation) => return Ok(None),
        result => result?,
    };
    if optional_directory(&pending, WORKSPACE)?.is_some() {
        return Ok(None);
    }
    let target = NewWorkspaceFolder::select(&receipt.parent, &receipt.name)?;
    if DirectoryId::read(&target.directory)? != receipt.parent_id {
        return Err(InstallError::DestinationMismatch);
    }
    finish(
        &namespace, &bundle, &pending, &receipt, &target, &original, false,
    )
    .map(Some)
}

/// Reconcile a previously prepared install at the same explicitly selected
/// destination. An already published tree can be confirmed after pin advances;
/// an unpublished tree can only be installed at the exact original pin.
/// An unrelated or missing destination is never treated as proof of publication.
pub fn recover_installation(
    app_data: &Path,
    authorized: &Pin,
    target: &NewWorkspaceFolder,
) -> std::result::Result<InstalledWorkspace, InstallError> {
    let namespace = NamespaceLease::acquire_if_present(app_data, false)?
        .ok_or(InstallError::NoPreparedInstallation)?;
    let scope = authorized.scope;
    let bundle = bundle_name(scope);
    let (pending, receipt, original) = read_bundle(&namespace, &bundle, scope)?;
    if receipt.parent != target.parent
        || receipt.name != target.name
        || receipt.parent_id != DirectoryId::read(&target.directory)?
    {
        return Err(InstallError::DestinationMismatch);
    }
    PinStore::open_in(&namespace.app_root, scope)?.with_stable_pin(|current| {
        finish(
            &namespace,
            &bundle,
            &pending,
            &receipt,
            target,
            &original,
            current == original && current == *authorized,
        )
    })
}

/// Move the binding's prepared bundle aside only if its original workspace and
/// marker are still inside it. The returned private directory retains the
/// receipt, drafts and plugin activation evidence. No destination is accessed.
pub fn retire_unpublished_installation(
    app_data: &Path,
    scope: PinScope,
) -> std::result::Result<PathBuf, InstallError> {
    let namespace = NamespaceLease::acquire(app_data, false)?;
    let bundle = bundle_name(scope);
    let (pending, receipt, _) = read_bundle(&namespace, &bundle, scope)?;
    let root = optional_directory(&pending, WORKSPACE)?
        .ok_or_else(|| InstallError::PublicationUnconfirmed(io::ErrorKind::NotFound.into()))?;
    verify_detached(&pending, &receipt)?;
    let retired = format!("retired-{}", uuid::Uuid::new_v4());
    let recovery_root = namespace.app_data.join(STAGING).join(&retired);
    namespace.verify()?;
    verify_child(&namespace.dir, &bundle, &pending)?;
    verify_workspace(&root, &receipt)?;
    verify_child(&pending, WORKSPACE, &root)?;
    rename_noreplace(&namespace.dir, &bundle, &namespace.dir, &retired)?;
    let confirm = || {
        flush_directories(&[&pending, &namespace.dir])?;
        namespace.verify()?;
        verify_child(&namespace.dir, &retired, &pending)
    };
    match confirm() {
        Ok(()) => Ok(recovery_root),
        Err(error) => Err(InstallError::RetirementUnconfirmed {
            recovery_root,
            error,
        }),
    }
}

fn read_bundle(
    namespace: &NamespaceLease,
    bundle: &str,
    scope: PinScope,
) -> std::result::Result<(Dir, Receipt, Pin), InstallError> {
    namespace.verify()?;
    let pending = match namespace.dir.open_dir_nofollow(bundle) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            return Err(InstallError::NoPreparedInstallation);
        }
        result => result?,
    };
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
    Ok((pending, receipt, original))
}

fn finish(
    namespace: &NamespaceLease,
    bundle: &str,
    pending: &Dir,
    receipt: &Receipt,
    target: &NewWorkspaceFolder,
    original: &Pin,
    may_publish: bool,
) -> std::result::Result<InstalledWorkspace, InstallError> {
    let verify_parent_and_bundle = || {
        target.verify(namespace)?;
        verify_child(&namespace.dir, bundle, pending)
    };
    if let Some(root) = optional_directory(pending, WORKSPACE)? {
        if !may_publish {
            return Err(InstallError::PinChanged);
        }
        // Commit the recovery bundle and evidence before the workspace can appear.
        flush_directories(&[pending, &namespace.dir])?;
        verify_parent_and_bundle()?;
        verify_detached(pending, receipt)?;
        verify_workspace(&root, receipt)?;
        verify_child(pending, WORKSPACE, &root)?;
        rename_noreplace(pending, WORKSPACE, &target.directory, &target.name).map_err(|error| {
            if error.kind() == io::ErrorKind::AlreadyExists {
                InstallError::DestinationOccupied
            } else {
                InstallError::PublicationUnconfirmed(error)
            }
        })?;
    }
    let confirm = || {
        verify_parent_and_bundle()?;
        verify_detached(pending, receipt)?;
        let root = target.directory.open_dir_nofollow(&target.name)?;
        verify_workspace(&root, receipt)?;
        let marker = root.open_dir_nofollow(MARKER)?;
        if DirectoryId::read(&marker)? != receipt.marker_id {
            return Err(invalid("Installation marker identity does not match"));
        }
        flush_directories(&[&target.directory, pending, &namespace.dir])?;
        verify_parent_and_bundle()?;
        verify_child(&target.directory, &target.name, &root)?;
        verify_child(&root, MARKER, &marker)?;
        Ok(InstalledWorkspace {
            path: target.parent.join(&target.name),
            recovery_root: namespace.app_data.join(STAGING).join(bundle),
            app_data: namespace.app_data.clone(),
            app_root: namespace.app_root.try_clone()?,
            target: NewWorkspaceFolder {
                parent: target.parent.clone(),
                name: target.name.clone(),
                directory: target.directory.try_clone()?,
            },
            root,
            marker,
            pin: *original,
        })
    };
    confirm().map_err(InstallError::PublicationUnconfirmed)
}

fn verify_detached(pending: &Dir, receipt: &Receipt) -> io::Result<()> {
    if DirectoryId::read(&pending.open_dir_nofollow(DRAFTS)?)? != receipt.drafts_id
        || optional_directory(pending, ACTIVATION)?
            .as_ref()
            .map(DirectoryId::read)
            .transpose()?
            != receipt.activation_id
    {
        return Err(invalid("Detached recovery directory changed"));
    }
    Ok(())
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

pub(super) fn require_absent(dir: &Dir, name: &str) -> io::Result<()> {
    match dir.symlink_metadata(name) {
        Ok(_) => Err(io::ErrorKind::AlreadyExists.into()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error),
    }
}

pub(super) fn verified_parent(
    path: &Path,
    excluded: Option<&same_file::Handle>,
) -> io::Result<Dir> {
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
        if durable_storage::is_git_metadata_component(name) {
            return Err(invalid("Workspace storage cannot be inside Git metadata"));
        }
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
        if durable_storage::is_sync_storage_boundary(|name| dir.symlink_metadata(name))? {
            return Err(io::ErrorKind::AlreadyExists.into());
        }
        require_absent(&dir, PRIVATE_STAGE)?;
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

pub(super) fn has_acl_grant(file: &File) -> io::Result<bool> {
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
