use std::{fs::File, io, path::Path};

/// Private, device-local storage. The caller owns a stable parent outside the workspace.
pub trait SyncStorageHost {
    type ObjectId: Eq;
    type ChangeStamp: Eq + Copy;

    /// Either both names switch or neither does. Never substitute sequential visible moves.
    fn exchange_directories(
        from: &cap_std::fs::Dir,
        old: &str,
        to: &cap_std::fs::Dir,
        new: &str,
    ) -> io::Result<()>;
    fn change_stamp(file: &File) -> io::Result<Self::ChangeStamp>;
    /// Volume and full object identifier of the held file, not its pathname.
    fn identity(file: &File) -> io::Result<(u64, Self::ObjectId)>;
    fn available_bytes(directory: &File) -> io::Result<u64>;
    /// Reject redirected or externally writable ancestors and require a local, user-owned destination.
    fn check_install_ancestor(directory: &File) -> io::Result<()>;
    fn check_install_destination(directory: &File) -> io::Result<()>;
    /// Keep a child directory bound across a move of the enclosing staging tree.
    fn open_install_child(parent: &cap_std::fs::Dir, name: &str) -> io::Result<cap_std::fs::Dir>;
    fn lock_reconstruction(
        app_root: &cap_std::fs::Dir,
        stage: &cap_std::fs::Dir,
    ) -> io::Result<File>;
    fn check_directory(directory: &File) -> io::Result<()>;
    fn check_record(file: &File) -> io::Result<()>;
    fn open_directory(path: &Path) -> io::Result<File>;
    fn create_directory(path: &Path) -> io::Result<()>;
    fn open_record(path: &Path) -> io::Result<File>;
    fn create_record(path: &Path) -> io::Result<File>;

    /// Hold until cleanup finishes. Contention must not wait or delete a live stage.
    fn lock_stage(parent: &Path) -> io::Result<File>;
}
