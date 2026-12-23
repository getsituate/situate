use super::Location;
use std::{
    io,
    path::{Path, PathBuf},
};

impl Location {
    pub fn supports_sync(&self) -> bool {
        if cfg!(target_os = "ios") {
            self.kind == "ios-documents"
        } else {
            self.kind == "path"
        }
    }

    pub fn sync_root(&self) -> io::Result<PathBuf> {
        if !self.supports_sync() {
            return Err(io::ErrorKind::Unsupported.into());
        }
        #[cfg(target_os = "ios")]
        return documents_root(self, &situate_host::fs::documents_directory()?);
        #[cfg(not(target_os = "ios"))]
        Ok(PathBuf::from(&self.handle))
    }
}

/// The destination can still be absent when checking a displaced binding.
pub fn sync_destination(path: &Path) -> Result<Location, String> {
    #[cfg(target_os = "ios")]
    return documents_location(
        path,
        &situate_host::fs::documents_directory()
            .map_err(|_| "native.provider.documents.unavailable")?,
    );
    #[cfg(not(target_os = "ios"))]
    super::location_at(path)
}

#[cfg(any(test, target_os = "ios"))]
fn documents_root(location: &Location, documents: &Path) -> io::Result<PathBuf> {
    if location.kind != "ios-documents" {
        return Err(io::ErrorKind::Unsupported.into());
    }
    if location.id == "ios-documents:" && location.handle == "." {
        return Ok(documents.to_owned());
    }
    let path = documents.join(&location.handle);
    let expected = documents_location(&path, documents).map_err(io::Error::other)?;
    if expected.id != location.id
        || expected.handle != location.handle
        || path.canonicalize()?.as_os_str() != path.as_os_str()
    {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    Ok(path)
}

#[cfg(any(test, target_os = "ios"))]
fn documents_location(path: &Path, documents: &Path) -> Result<Location, String> {
    let invalid = "native.provider.documents.outside";
    let tail = path.strip_prefix(documents).map_err(|_| invalid)?;
    let parts: Vec<_> = tail
        .to_str()
        .ok_or(invalid)?
        .split(std::path::is_separator)
        .collect();
    if parts.iter().any(|part| matches!(*part, "" | "." | "..")) {
        return Err(invalid.into());
    }
    let relative = parts.join("/");
    Ok(Location {
        id: format!("ios-documents:{relative}"),
        kind: "ios-documents".into(),
        name: (*parts.last().ok_or(invalid)?).into(),
        display: crate::messages::error(
            "native.provider.documents.path",
            serde_json::json!({"path": relative}),
        ),
        handle: relative,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn restored_documents_keep_their_binding_when_the_container_moves() {
        let temp = tempfile::tempdir().unwrap();
        let base = temp.path().canonicalize().unwrap();
        let documents = base.join("new/Documents");
        let folder = documents.join("Notes").join("Garden");
        std::fs::create_dir_all(&folder).unwrap();
        let old = base.join("old/Documents");
        let mut location = documents_location(&old.join("Notes").join("Garden"), &old).unwrap();
        assert_eq!(location.id, "ios-documents:Notes/Garden");
        assert_eq!(location.handle, "Notes/Garden");
        assert_eq!(location.name, "Garden");
        assert_eq!(documents_root(&location, &documents).unwrap(), folder);
        assert!(documents_location(&documents.join("../Library"), &documents).is_err());
        assert!(documents_location(&base.join("outside"), &documents).is_err());
        location.kind = "ios-bookmark".into();
        assert!(documents_root(&location, &documents).is_err());
    }

    #[cfg(unix)]
    #[test]
    fn documents_handles_cannot_follow_a_link_out_of_the_container() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().canonicalize().unwrap();
        let documents = root.join("Documents");
        std::fs::create_dir(&documents).unwrap();
        let link = documents.join("Link");
        std::os::unix::fs::symlink(&root, &link).unwrap();
        let location = documents_location(&link, &documents).unwrap();
        assert!(documents_root(&location, &documents).is_err());
    }
}
