use super::*;
use crate::{
    durable_storage::SyncBatch,
    sync_pin::{Pin, PinScope, PinStore},
};
use std::{os::fd::AsRawFd, path::Component};

const DRAFTS: &str = "file-drafts";
const ACTIVATION: &str = "plugin-activation";

#[derive(Debug)]
pub enum InstallError {
    Storage(io::Error),
    PinChanged,
    /// The atomic rename found an existing destination and did not publish.
    DestinationOccupied,
    /// The workspace may already be visible. Never remove or replace it.
    PublicationUnconfirmed(io::Error),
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
    detached: Detached,
}

struct Detached {
    bundle: Dir,
    drafts: Dir,
    activation: Option<Dir>,
}

impl Detached {
    fn verify(&self, namespace: &NamespaceLease, name: &str) -> io::Result<()> {
        verify_child(&namespace.dir, name, &self.bundle)?;
        verify_child(&self.bundle, DRAFTS, &self.drafts)?;
        match &self.activation {
            Some(dir) => verify_child(&self.bundle, ACTIVATION, dir),
            None => require_absent(&self.bundle, ACTIVATION),
        }
    }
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
        let namespace = NamespaceLease::acquire(&self.app_data, false)?;
        if identity(&namespace.app_root)? != identity(&self.app_root)? {
            return Err(invalid("Application data directory changed").into());
        }
        PinStore::open_in(&namespace.app_root, self.pin.scope)?.with_stable_pin(|current| {
            if current != self.pin {
                return Err(InstallError::PinChanged);
            }
            self.detached
                .verify(&namespace, &bundle_name(self.pin.scope))?;
            require_absent(&self.detached.bundle, WORKSPACE)?;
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
    pub fn app_data_path(&self) -> &Path {
        &self.installation.app_data
    }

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
        crate::workspaces::sync_destination(self.path())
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
        require_absent(&reservation.namespace.dir, &bundle)?;
        let pending = &reservation.pending;
        let root = reservation.workspace.as_ref().unwrap();
        let marker = reservation.marker.as_ref().unwrap();
        if root.try_clone()?.into_std_file().metadata()?.dev()
            != target
                .directory
                .try_clone()?
                .into_std_file()
                .metadata()?
                .dev()
        {
            return Err(io::Error::from(io::ErrorKind::CrossesDevices).into());
        }
        let plugins = pending.open_dir_nofollow(reservation.child_name(self.plugins.path())?)?;
        let activation = optional_directory(&plugins, "activation")?;
        if activation.is_some() {
            rename_noreplace(&plugins, "activation", pending, ACTIVATION)?;
        }
        let draft_name = reservation.child_name(self.drafts.recovery_root())?;
        let drafts = pending.open_dir_nofollow(draft_name)?;
        rename_noreplace(pending, draft_name, pending, DRAFTS)?;
        let detached = Detached {
            bundle: pending.try_clone()?,
            drafts,
            activation,
        };
        reservation.verify()?;
        plugins.remove_open_dir_all()?;
        reservation.verify()?;
        host::publish_workspace_marker(root, UNPUBLISHED_MARKER, marker)?;
        reservation.marker_name = MARKER;
        reservation.verify()?;
        let mut batch = SyncBatch::default();
        content::sync_tree_in_batch(pending, &mut batch).map_err(io::Error::other)?;
        batch.finish()?;

        reservation.verify()?;
        let namespace = &reservation.namespace;
        PinStore::open_in(&namespace.app_root, expected.scope)?.with_stable_pin(|current| {
            if current != *expected {
                return Err(InstallError::PinChanged);
            }
            // Keep detached drafts and activation evidence durable before making
            // the workspace visible. No destination is recorded on disk.
            rename_noreplace(&namespace.dir, &reservation.name, &namespace.dir, &bundle)?;
            reservation.name = bundle.clone();
            flush_directories(&[pending, &namespace.dir])?;
            target.verify(namespace)?;
            detached.verify(namespace, &bundle)?;
            verify_child(pending, WORKSPACE, root)?;
            require_private_directory(&root.try_clone()?.into_std_file().metadata()?)?;
            verify_child(root, MARKER, marker)?;
            rename_noreplace(pending, WORKSPACE, &target.directory, &target.name).map_err(
                |error| {
                    if error.kind() == io::ErrorKind::AlreadyExists {
                        InstallError::DestinationOccupied
                    } else {
                        InstallError::PublicationUnconfirmed(error)
                    }
                },
            )?;
            reservation.cleanup_pending = false;
            let confirm = || {
                flush_directories(&[&target.directory, pending, &namespace.dir])?;
                target.verify(namespace)?;
                detached.verify(namespace, &bundle)?;
                verify_child(&target.directory, &target.name, root)?;
                verify_child(root, MARKER, marker)?;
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
                    root: root.try_clone()?,
                    marker: marker.try_clone()?,
                    pin: *expected,
                    detached,
                })
            };
            confirm().map_err(InstallError::PublicationUnconfirmed)
        })
    }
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
    let (anchor, components) = situate_host::fs::storage_root(path)?;
    if path.to_str().is_none() || components.as_path().as_os_str().is_empty() {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    let mut dir = durable_storage::open_sync_storage_parent(&anchor)?;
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
