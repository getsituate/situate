use crate::content::{
    history_records::{Envelope, Fact},
    sync_conflicts::apply::retention::addition,
};
use crate::{content::history_records::Operation, sync_git_snapshot::GitHistoryRoots};
use git2::{ObjectType, Oid, Repository};

struct Graph {
    repo: Repository,
    roots: GitHistoryRoots,
}

impl Graph {
    fn new(path: &std::path::Path) -> Self {
        let mut graph = Self {
            repo: Repository::init_bare(path).unwrap(),
            roots: GitHistoryRoots {
                active: Oid::ZERO_SHA1,
                retained: vec![],
            },
        };
        let blob = graph.repo.blob(b"base").unwrap();
        let tree = {
            let mut builder = graph.repo.treebuilder(None).unwrap();
            for name in ["a", "b"] {
                builder.insert(name, blob, 0o100644).unwrap();
            }
            builder.write().unwrap()
        };
        graph.roots.active = graph.commit(None, tree, Fact::Change);
        graph
    }

    fn commit(&mut self, parent: Option<Oid>, tree: Oid, fact: Fact) -> Oid {
        let previous = parent.map(|id| self.repo.find_commit(id).unwrap());
        let message = Envelope {
            version: 1,
            parent_tree: previous.as_ref().map(|c| c.tree_id().to_string()),
            result_tree: tree.to_string(),
            fact,
        }
        .message("Edit")
        .unwrap();
        let signature = git2::Signature::now("Fixture", "test@example.invalid").unwrap();
        self.repo
            .commit(
                None,
                &signature,
                &signature,
                &message,
                &self.repo.find_tree(tree).unwrap(),
                &previous.iter().collect::<Vec<_>>(),
            )
            .unwrap()
    }

    fn edit(&mut self, parent: Oid, path: &str, value: u8) -> Oid {
        let tree = self.repo.find_commit(parent).unwrap().tree_id();
        let next = {
            let mut builder = self
                .repo
                .treebuilder(Some(&self.repo.find_tree(tree).unwrap()))
                .unwrap();
            builder
                .insert(path, self.repo.blob(&[value]).unwrap(), 0o100644)
                .unwrap();
            builder.write().unwrap()
        };
        let boundary = self.commit(
            Some(parent),
            tree,
            Fact::Boundary {
                operation: Operation::Write { path: path.into() },
                expected_tree: next.to_string(),
                patches: vec![],
            },
        );
        self.commit(
            Some(boundary),
            next,
            Fact::Completed {
                boundary: boundary.to_string(),
            },
        )
    }

    fn merge(&mut self, value: u8) {
        let local = self.edit(self.roots.active, "a", value);
        let incoming = self.edit(self.roots.active, "b", value);
        let mut builder = self
            .repo
            .treebuilder(Some(&self.repo.find_commit(local).unwrap().tree().unwrap()))
            .unwrap();
        builder
            .insert("b", self.repo.blob(&[value]).unwrap(), 0o100644)
            .unwrap();
        let tree = builder.write().unwrap();
        let record = Envelope {
            version: 1,
            parent_tree: Some(self.repo.find_commit(local).unwrap().tree_id().to_string()),
            result_tree: tree.to_string(),
            fact: Fact::Merge {
                label: "Copy".into(),
                operations: vec![],
            },
        };
        let body = addition::commit_body(&record, local, incoming).unwrap();
        self.roots.active = self
            .repo
            .odb()
            .unwrap()
            .write(ObjectType::Commit, body.as_bytes())
            .unwrap();
    }
}

#[cfg(any(target_os = "macos", windows))]
pub(in crate::content::git_snapshot) fn merged_history(root: &std::path::Path, count: u8) {
    let mut graph = Graph::new(&root.join(".situate/history.git"));
    for i in 1..=count {
        graph.merge(i);
    }
    for file in ["a", "b"] {
        std::fs::write(root.join(file), [count]).unwrap();
    }
    super::super::install_staged_refs(&graph.repo, &graph.roots).unwrap();
}

#[test]
fn every_clean_merge_is_verified_without_retained_refs() {
    let dir = tempfile::tempdir().unwrap();
    let mut graph = Graph::new(dir.path());
    let mut expected = Vec::new();
    for i in 1..=35 {
        graph.merge(i);
        expected.push(graph.roots.active);
    }
    let (objects, verified) =
        super::super::validate_closure(&graph.repo, &graph.roots, None).unwrap();
    assert_eq!(verified.len(), expected.len());
    for id in expected {
        let merge = graph.repo.find_commit(id).unwrap();
        let proof = &verified[&id];
        assert_eq!(proof.writes, ["a", "b"]);
        assert_eq!(
            merge.parent_ids().collect::<Vec<_>>(),
            [proof.local_predecessor, proof.incoming_source]
        );
        assert!(objects.contains_key(&proof.incoming_source));
    }
}

#[test]
fn an_invalid_merge_hidden_on_the_second_parent_is_not_admitted() {
    let dir = tempfile::tempdir().unwrap();
    let mut graph = Graph::new(dir.path());
    let base = graph.roots.active;
    graph.merge(1);
    let tree = graph.repo.find_commit(base).unwrap().tree_id();
    let local = graph.commit(Some(base), tree, Fact::Observation);
    let repo = &graph.repo;
    let db = repo.odb().unwrap();
    let raw = db.read(graph.roots.active).unwrap();
    let forged = std::str::from_utf8(raw.data())
        .unwrap()
        .replace("native.history.externalChanges", "unverified");
    let incoming = db.write(ObjectType::Commit, forged.as_bytes()).unwrap();
    let record = Envelope {
        version: 1,
        parent_tree: Some(repo.find_commit(local).unwrap().tree_id().to_string()),
        result_tree: repo.find_commit(incoming).unwrap().tree_id().to_string(),
        fact: Fact::Merge {
            label: "Copy".into(),
            operations: vec![],
        },
    };
    let body = addition::commit_body(&record, local, incoming).unwrap();
    let active = db.write(ObjectType::Commit, body.as_bytes()).unwrap();
    // The outer merge itself is reproducible. Admission must visit its parents too.
    addition::verify(repo, &repo.find_commit(active).unwrap()).unwrap();
    let roots = GitHistoryRoots {
        active,
        retained: vec![],
    };
    assert!(super::super::validate_closure(repo, &roots, None).is_err());
}

#[test]
fn rejects_forged_operations_trees_and_parent_lists() {
    let dir = tempfile::tempdir().unwrap();
    let mut graph = Graph::new(dir.path());
    graph.merge(1);
    let repo = &graph.repo;
    let merge = repo.find_commit(graph.roots.active).unwrap();
    let db = repo.odb().unwrap();
    let raw = db.read(merge.id()).unwrap();
    let body = std::str::from_utf8(raw.data()).unwrap();
    let incoming = merge.parent_id(1).unwrap();
    let local = merge.parent(0).unwrap();
    for forged in [
        body.replace("[]", r#"[{"kind":"delete","source":"a"}]"#),
        body.replace(&merge.tree_id().to_string(), &local.tree_id().to_string()),
        body.replace(&format!("parent {incoming}\n"), ""),
        body.replace(&incoming.to_string(), &local.id().to_string()),
        body.replace(
            &format!("parent {incoming}"),
            &format!("parent {incoming}\nparent {incoming}"),
        ),
        body.replace("native.history.externalChanges", "unverified"),
    ] {
        let id = db.write(ObjectType::Commit, forged.as_bytes()).unwrap();
        assert_ne!(id, merge.id());
        let roots = GitHistoryRoots {
            active: id,
            retained: vec![],
        };
        assert!(super::super::validate_closure(repo, &roots, None).is_err());
    }
}
