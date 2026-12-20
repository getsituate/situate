use git2::{ObjectType, Oid, Repository};

use super::{
    ComparedEntry, ConflictPlan, EntryKind, Proposal, ReviewReason, invalid, plan_conflicts,
    verified_blob,
};
use crate::{
    content::{FileContent, Result, classify_file},
    sync_git_snapshot::ValidatedGitHistory,
    sync_pack::StagedPack,
};

const MAX_PREVIEW_BYTES: usize = 1024 * 1024;
const MAX_PREVIEW_LINES: usize = 4_000;
const MAX_ITEMS: usize = 128;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Text,
    Binary,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Side {
    Text {
        path: String,
        text: String,
    },
    Binary {
        path: String,
        byte_length: usize,
        revision: Oid,
    },
    Absent,
    Unproven,
    PreviewUnavailable {
        path: String,
        byte_length: usize,
    },
}

pub struct Item {
    path: String,
    kind: Kind,
    local: ComparedEntry,
    incoming: ComparedEntry,
}

impl Item {
    pub fn path(&self) -> &str {
        &self.path
    }
    pub fn kind(&self) -> Kind {
        self.kind
    }
}

pub struct Reviews(Vec<Item>);

impl Reviews {
    /// Both histories must remain privately staged for the caller's lifetime.
    /// Unrelated, non-diverged, or unsupported histories cannot offer a review.
    pub fn plan(
        local: &StagedPack,
        local_tip: Oid,
        incoming: &ValidatedGitHistory,
    ) -> Result<Self> {
        let incoming_repo = Repository::open_bare(incoming.path())?;
        let plan = plan_conflicts(
            local.repository(),
            local_tip,
            &incoming_repo,
            incoming.roots().active,
        )?;
        Ok(Self::from_plan(plan))
    }

    fn from_plan(plan: ConflictPlan) -> Self {
        let items = plan
            .entries
            .into_iter()
            .filter_map(|entry| {
                let kind = match entry.proposal {
                    Proposal::Review(ReviewReason::Text) => Kind::Text,
                    Proposal::Review(ReviewReason::Binary) => Kind::Binary,
                    _ => return None,
                };
                let path = [&entry.local, &entry.incoming]
                    .into_iter()
                    .find_map(|side| {
                        let ComparedEntry::Present(version) = side else {
                            return None;
                        };
                        Some(version.path.clone())
                    })?;
                Some(Item {
                    path,
                    kind,
                    local: entry.local,
                    incoming: entry.incoming,
                })
            })
            .take(MAX_ITEMS)
            .collect();
        Self(items)
    }

    pub fn items(&self) -> &[Item] {
        &self.0
    }

    pub fn read(
        &self,
        local: &StagedPack,
        incoming: &ValidatedGitHistory,
        index: usize,
    ) -> Result<(Side, Side)> {
        let item = self.0.get(index).ok_or_else(invalid)?;
        let incoming = Repository::open_bare(incoming.path())?;
        Ok((
            read_side(local.repository(), item.kind, &item.local)?,
            read_side(&incoming, item.kind, &item.incoming)?,
        ))
    }
}

fn read_side(repo: &Repository, kind: Kind, side: &ComparedEntry) -> Result<Side> {
    let version = match side {
        ComparedEntry::Absent => return Ok(Side::Absent),
        ComparedEntry::Unproven => return Ok(Side::Unproven),
        ComparedEntry::Present(version) => version,
    };
    let EntryKind::File { blob, .. } = version.kind else {
        return Ok(Side::Unproven);
    };
    let (byte_length, object) = repo.odb()?.read_header(blob)?;
    if object != ObjectType::Blob {
        return Err(invalid());
    }
    let path = version.path.clone();
    if kind == Kind::Binary {
        return Ok(Side::Binary {
            path,
            byte_length,
            revision: blob,
        });
    }
    if byte_length > MAX_PREVIEW_BYTES {
        return Ok(Side::PreviewUnavailable { path, byte_length });
    }
    let bytes = verified_blob(repo, blob)?;
    let FileContent::Text(text) = classify_file(bytes.content())? else {
        return Err(invalid());
    };
    if text
        .bytes()
        .filter(|byte| *byte == b'\n')
        .nth(MAX_PREVIEW_LINES - 1)
        .is_some()
    {
        return Ok(Side::PreviewUnavailable { path, byte_length });
    }
    Ok(Side::Text {
        path,
        text: text.to_owned(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reviews_include_proven_text_and_binary_but_not_unrelated_path_occupants() {
        let (mut local, mut incoming, _) =
            super::super::tests::diverged(&[("Note.md", b"base\n"), ("Image.dat", b"\x00aa")]);
        local.observe(&[
            ("Note.md", b"left\n"),
            ("Image.dat", b"\x00bb"),
            ("Reuse.md", b"left identity"),
        ]);
        incoming.observe(&[
            ("Note.md", b"right\n"),
            ("Image.dat", b"\x00cc"),
            ("Reuse.md", b"right identity"),
        ]);
        let reviews = Reviews::from_plan(super::super::tests::plan(&local, &incoming));
        let names = reviews.items().iter().map(Item::path).collect::<Vec<_>>();
        assert_eq!(names, ["Image.dat", "Note.md"]);
        let image = &reviews.items()[0];
        let left = read_side(&local.repo, image.kind(), &image.local).unwrap();
        let right = read_side(&incoming.repo, image.kind(), &image.incoming).unwrap();
        let (
            Side::Binary {
                byte_length: left_size,
                revision: left_revision,
                ..
            },
            Side::Binary {
                byte_length: right_size,
                revision: right_revision,
                ..
            },
        ) = (left, right)
        else {
            panic!("expected binary metadata");
        };
        assert_eq!(left_size, right_size);
        assert_ne!(left_revision, right_revision);
        let note = &reviews.items()[1];
        assert_eq!(
            read_side(&incoming.repo, note.kind(), &note.incoming).unwrap(),
            Side::Text {
                path: "Note.md".into(),
                text: "right\n".into()
            }
        );
    }

    #[test]
    fn full_preview_preserves_bytes_and_checks_both_limits() {
        let temp = tempfile::tempdir().unwrap();
        let repo = Repository::init_bare(temp.path()).unwrap();
        let path = "notes/test.md".to_owned();
        let side = |bytes: &[u8]| {
            ComparedEntry::Present(super::super::EntryVersion {
                path: path.clone(),
                kind: EntryKind::File {
                    blob: repo.blob(bytes).unwrap(),
                    mode: 0o100644,
                },
            })
        };
        let bytes = b"Ends\r\n\r\n";
        assert_eq!(
            read_side(&repo, Kind::Text, &side(bytes)).unwrap(),
            Side::Text {
                path: path.clone(),
                text: "Ends\r\n\r\n".to_owned()
            }
        );
        assert_eq!(
            read_side(&repo, Kind::Binary, &side(bytes)).unwrap(),
            Side::Binary {
                path: path.clone(),
                byte_length: bytes.len(),
                revision: Oid::hash_object(ObjectType::Blob, bytes).unwrap()
            }
        );
        for bytes in [
            vec![b'a'; MAX_PREVIEW_BYTES + 1],
            vec![b'\n'; MAX_PREVIEW_LINES],
        ] {
            assert_eq!(
                read_side(&repo, Kind::Text, &side(&bytes)).unwrap(),
                Side::PreviewUnavailable {
                    path: path.clone(),
                    byte_length: bytes.len()
                }
            );
        }
        assert_eq!(
            read_side(&repo, Kind::Text, &ComparedEntry::Absent).unwrap(),
            Side::Absent
        );
        assert_eq!(
            read_side(&repo, Kind::Text, &ComparedEntry::Unproven).unwrap(),
            Side::Unproven
        );
    }
}
