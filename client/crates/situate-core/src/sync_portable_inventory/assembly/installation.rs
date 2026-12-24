use super::*;
use crate::{
    durable_storage::SyncBatch,
    sync_pin::{Pin, PinScope, PinStore},
};
use std::path::Component;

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
        if directory_id(&namespace.app_root)? != directory_id(&self.app_root)? {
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
        let current = verified_parent(&self.parent, Some(&directory_id(&namespace.app_root)?))?;
        if directory_id(&self.directory)? != directory_id(&current)? {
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
        if directory_id(root)?.0 != directory_id(&target.directory)?.0 {
            return Err(io::Error::from(io::ErrorKind::CrossesDevices).into());
        }
        let plugins = pending.open_dir_nofollow(reservation.child_name(self.plugins.path())?)?;
        let activation = optional_directory(&plugins, "activation")?;
        if activation.is_some() {
            rename_noreplace(&plugins, "activation", pending, ACTIVATION)?;
        }
        let draft_name = reservation.child_name(self.drafts.recovery_root())?;
        let drafts = SyncStorage::open_install_child(pending, draft_name)?;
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
        // Windows cannot reopen immutable Git objects for flushing. Their creation
        // handles flush the bytes; sync_history flushes directories and controls.
        let history: &[&str] = if cfg!(windows) {
            &[WORKSPACE, MARKER, "history.git"]
        } else {
            &[]
        };
        content::sync_tree_with_history(pending, &mut batch, history).map_err(io::Error::other)?;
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
            SyncStorage::check_directory(&root.try_clone()?.into_std_file())?;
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
    match SyncStorage::open_install_child(dir, name) {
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

pub(super) fn verified_parent(path: &Path, excluded: Option<&DirectoryId>) -> io::Result<Dir> {
    let (anchor, components) = host::storage_root(path)?;
    if path.to_str().is_none() || components.as_path().as_os_str().is_empty() {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    let mut dir = durable_storage::open_sync_storage_parent(&anchor)?;
    for component in components {
        let Component::Normal(name) = component else {
            return Err(io::ErrorKind::InvalidInput.into());
        };
        if durable_storage::is_git_metadata_component(name) {
            return Err(invalid("Workspace storage cannot be inside Git metadata"));
        }
        dir = dir.open_dir_nofollow(name)?;
        SyncStorage::check_install_ancestor(&dir.try_clone()?.into_std_file())?;
        if let Some(excluded) = excluded
            && &directory_id(&dir)? == excluded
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
    SyncStorage::check_install_destination(&dir.try_clone()?.into_std_file())?;
    Ok(dir)
}

fn invalid_input(message: String) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, message)
}
