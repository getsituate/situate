use std::time::Duration;

use super::*;

fn entry(mode: &[u8], name: &[u8], target: u8) -> Vec<u8> {
    [mode, b" ", name, b"\0", &[target; 20]].concat()
}

fn parse_tree(bytes: &[u8]) -> io::Result<Node> {
    let mut budget = MAX_EXPANDED_ENTRIES;
    tree(bytes, &mut budget)
}

#[test]
fn rejects_unsupported_paths_modes_and_tree_order() {
    for (mode, name) in [
        (b"100644".as_slice(), b"../escape".as_slice()),
        (b"100644", b"file:stream"),
        (b"100644", b".GIT"),
        (b"100644", ".gi\u{200c}t".as_bytes()),
        (b"100644", b"\xff"),
        (b"100644", b"trailing."),
        (b"120000", b"symlink"),
        (b"160000", b"submodule"),
        (b"040000", b"not-canonical"),
    ] {
        assert_eq!(
            parse_tree(&entry(mode, name, 1)).err().unwrap().kind(),
            io::ErrorKind::InvalidData
        );
    }
    for (first, second) in [(b"Note".as_slice(), b"note".as_slice()), (b"z", b"a")] {
        let bytes = [entry(b"100644", first, 2), entry(b"100644", second, 3)].concat();
        assert!(parse_tree(&bytes).is_err());
    }
    let mut budget = 1;
    let two = [entry(b"100644", b"a", 2), entry(b"100755", b"b", 3)].concat();
    assert_eq!(
        tree(&two, &mut budget).err().unwrap().kind(),
        io::ErrorKind::FileTooLarge
    );
}

#[test]
fn matching_tree_layouts_reuse_only_the_names_and_modes() {
    let mut graph = Graph::new(4, Instant::now() + Duration::from_secs(2));
    let first = [entry(b"100644", b"a", 3), entry(b"100644", b"b", 4)].concat();
    let next = [entry(b"100644", b"a", 4), entry(b"100644", b"b", 3)].concat();
    let duplicate = [entry(b"100644", b"a", 4), entry(b"100644", b"A", 3)].concat();
    for (id, body) in [(1, &first), (2, &next)] {
        graph
            .add([id; 20], Kind::Tree, body.len() as u64, || Ok(body))
            .unwrap();
    }
    assert_eq!(graph.nodes[1].edges[0].id, [4; 20]);
    assert_eq!(graph.nodes[1].edges[1].id, [3; 20]);
    assert_eq!(
        graph
            .add([5; 20], Kind::Tree, duplicate.len() as u64, || Ok(
                duplicate
            ))
            .unwrap_err()
            .kind(),
        io::ErrorKind::InvalidData
    );
}

#[test]
fn graph_charges_the_network_inflation_budget_across_objects() {
    let mut graph = Graph::new(5, Instant::now() + Duration::from_secs(2));
    let mut bytes = NETWORK_PREFLIGHT_CAPS.inflated_bytes;
    for id in 1..=4 {
        let size = bytes.min(NETWORK_PREFLIGHT_CAPS.object_bytes);
        graph.add([id; 20], Kind::Blob, size, || Ok([])).unwrap();
        bytes -= size;
    }
    assert_eq!(bytes, 0);
    assert_eq!(
        graph
            .add([5; 20], Kind::Blob, 1, || Ok([]))
            .unwrap_err()
            .kind(),
        io::ErrorKind::FileTooLarge
    );
}

#[test]
fn accepts_utf8_names_without_accepting_normalization_aliases() {
    let utf8 = entry(b"100644", "Über?\".md".as_bytes(), 2);
    assert!(parse_tree(&utf8).is_ok());
    let alias = entry(b"100644", "u\u{308}ber?\".md".as_bytes(), 2);
    let error = parse_tree(&[alias, utf8].concat()).err().unwrap();
    assert!(
        error
            .to_string()
            .contains("Duplicate portable Git tree name")
    );
}

#[test]
fn two_parents_require_a_resolution_or_workspace_commit() {
    const ADDITION_MESSAGE: &str = "native.history.externalChanges\n\nSituate-History: ";
    const TREE: &str = "tree 0101010101010101010101010101010101010101\n";
    const PARENT: &str = "parent 0202020202020202020202020202020202020202\n";
    const PERSON: &str =
        "author Test <test@example.invalid> 1 +0000\ncommitter Test <test@example.invalid> 1 +0000";
    let parse = |text: String| commit(text.as_bytes());
    let valid = parse(format!("{TREE}{PARENT}{PERSON}\n\nFixture\n")).unwrap();
    assert_eq!(valid.edges.len(), 2);
    assert_eq!(valid.edges[0].id, [1; 20]);
    assert_eq!(valid.edges[1].id, [2; 20]);
    let side = parse(format!(
        "{TREE}{PARENT}{PARENT}{PERSON}\n\n{ADDITION_MESSAGE}{{}}"
    ))
    .unwrap();
    assert_eq!(side.edges.len(), 3);
    let merge = parse(format!(
        "{TREE}{PARENT}{PARENT}{PERSON}\n\n{WORKSPACE_MESSAGE}"
    ))
    .unwrap();
    assert!(merge.shape == Shape::WorkspaceCommit);
    assert!(parse(format!("{TREE}{PERSON}\n\n{WORKSPACE_MESSAGE}")).is_err());
    for invalid in [
        format!("{TREE}{TREE}{PERSON}\n\nFixture"),
        format!("{TREE}{PARENT}{PARENT}{PERSON}\n\nFixture"),
        format!("{TREE}{PARENT}{PARENT}{PARENT}{PERSON}\n\n{ADDITION_MESSAGE}{{}}"),
        format!("{TREE}{PERSON}\nencoding UTF-8\n\nFixture"),
        format!("{TREE}{PERSON}\n\n\0"),
        format!("{TREE}{}\n\nFixture", PERSON.replace("+0000", "+0060")),
    ] {
        assert!(parse(invalid).is_err());
    }
}

fn node(kind: Kind, children: &[(Kind, u8)]) -> Node {
    Node {
        kind,
        edges: children
            .iter()
            .map(|&(kind, id)| Edge {
                id: [id; 20],
                kind,
                name_bytes: 1,
                marker: false,
            })
            .collect(),
        shape: Shape::Ordinary,
    }
}

fn verify(nodes: &[Node], roots: &[Id]) -> io::Result<()> {
    let ids = (0..nodes.len()).map(|i| ([(i + 1) as u8; 20], i)).collect();
    closure(
        nodes,
        &ids,
        roots,
        Instant::now() + Duration::from_secs(2),
        &VerifiedGraph::default(),
    )
    .map(drop)
}

#[test]
fn closure_requires_exact_typed_reachability_across_all_roots() {
    let mut nodes = [
        node(Kind::Commit, &[(Kind::Tree, 3)]),
        node(Kind::Commit, &[(Kind::Tree, 3)]),
        node(Kind::Tree, &[(Kind::Blob, 4)]),
        node(Kind::Blob, &[]),
    ];
    verify(&nodes, &[[1; 20], [2; 20]]).unwrap();
    assert!(verify(&nodes, &[[1; 20]]).is_err());
    assert!(verify(&nodes[..3], &[[1; 20], [2; 20]]).is_err());
    nodes[3].kind = Kind::Tree;
    assert!(verify(&nodes, &[[1; 20], [2; 20]]).is_err());
    nodes[2] = node(Kind::Tree, &[(Kind::Tree, 4)]);
    nodes[3] = node(Kind::Tree, &[(Kind::Tree, 3)]);
    assert!(verify(&nodes, &[[1; 20], [2; 20]]).is_err());
}

fn range(first: u8, nodes: Vec<Node>) -> Graph {
    let mut graph = Graph::new(nodes.len(), Instant::now() + Duration::from_secs(2));
    for index in 0..nodes.len() {
        graph.ids.insert([first + index as u8; 20], index);
    }
    graph.nodes = nodes;
    graph
}

#[test]
fn an_extension_must_preserve_the_entire_verified_prefix() {
    let mut prefix = VerifiedGraph::default();
    let mut base = range(
        1,
        vec![
            node(Kind::Commit, &[(Kind::Tree, 3)]),
            node(Kind::Commit, &[(Kind::Tree, 3)]),
            node(Kind::Tree, &[]),
        ],
    );
    base.remaining_bytes -= 100;
    prefix.extend(base, &[[1; 20], [2; 20]]).unwrap();
    let next = || {
        range(
            4,
            vec![node(Kind::Commit, &[(Kind::Tree, 3), (Kind::Commit, 1)])],
        )
    };
    let roots = [[4; 20], [2; 20]];
    assert!(prefix.extend(next(), &roots[..1]).is_err());
    let mut wrong_type = next();
    wrong_type.nodes[0].edges[0].id = [1; 20];
    assert!(prefix.extend(wrong_type, &roots).is_err());
    let duplicate = range(3, vec![node(Kind::Tree, &[])]);
    assert!(prefix.extend(duplicate, &[[1; 20], [2; 20]]).is_err());
    let mut excess = next();
    excess.remaining_bytes = 99;
    assert_eq!(
        prefix.extend(excess, &roots).unwrap_err().kind(),
        io::ErrorKind::FileTooLarge
    );
    assert_eq!(prefix.objects.len(), 3);
    prefix.extend(next(), &roots).unwrap();
    assert_eq!(prefix.objects.len(), 4);
}

#[test]
fn segmented_graph_requires_every_dependency_and_a_signed_final_closure() {
    let mut prefix = VerifiedGraph::default();
    let blob = || range(1, vec![node(Kind::Blob, &[])]);
    let tree = || range(2, vec![node(Kind::Tree, &[(Kind::Blob, 1)])]);
    assert!(prefix.append_range(tree(), None).is_err());
    prefix.append_range(blob(), None).unwrap();
    assert!(prefix.finish_ranges(&[[1; 20]], None).is_err());
    assert!(prefix.append_range(blob(), None).is_err());
    prefix.append_range(tree(), None).unwrap();
    let commit = range(3, vec![node(Kind::Commit, &[(Kind::Tree, 2)])]);
    prefix.append_range(commit, None).unwrap();
    prefix.finish_ranges(&[[3; 20]], None).unwrap();

    let mut extension = VerifiedGraph::from_base(Some(&prefix));
    assert!(extension.append_range(blob(), Some(&prefix)).is_err());
    let wrong = range(4, vec![node(Kind::Commit, &[(Kind::Tree, 1)])]);
    assert!(extension.append_range(wrong, Some(&prefix)).is_err());
    let branch = range(4, vec![node(Kind::Commit, &[(Kind::Tree, 2)])]);
    extension.append_range(branch, Some(&prefix)).unwrap();
    assert!(extension.finish_ranges(&[[4; 20]], Some(&prefix)).is_err());
    extension
        .finish_ranges(&[[3; 20], [4; 20]], Some(&prefix))
        .unwrap();
    let extra = range(5, vec![node(Kind::Blob, &[])]);
    extension.append_range(extra, Some(&prefix)).unwrap();
    assert!(
        extension
            .finish_ranges(&[[3; 20], [4; 20]], Some(&prefix))
            .is_err()
    );
}

#[test]
fn reusing_a_subtree_charges_its_full_extent_to_each_new_path() {
    let mut prefix = VerifiedGraph::default();
    let base = range(
        1,
        vec![
            node(Kind::Commit, &[(Kind::Tree, 2)]),
            node(Kind::Tree, &vec![(Kind::Blob, 3); MAX_EXPANDED_ENTRIES / 2]),
            node(Kind::Blob, &[]),
        ],
    );
    prefix.extend(base, &[[1; 20]]).unwrap();
    let next = range(
        4,
        vec![
            node(Kind::Commit, &[(Kind::Tree, 5), (Kind::Commit, 1)]),
            node(Kind::Tree, &[(Kind::Tree, 2), (Kind::Tree, 2)]),
        ],
    );
    assert_eq!(
        next.verify(&[[4; 20]], &prefix).unwrap_err().kind(),
        io::ErrorKind::FileTooLarge
    );
}

#[test]
fn segmented_directories_charge_repeated_expansion_across_packs() {
    let mut prefix = VerifiedGraph::default();
    let children = vec![(Kind::Blob, 1); MAX_EXPANDED_ENTRIES / 2];
    let leaves = range(
        1,
        vec![
            node(Kind::Blob, &[]),
            node(Kind::Tree, &children),
            node(Kind::Tree, &children),
        ],
    );
    prefix.append_range(leaves, None).unwrap();
    let root = |child| {
        range(
            4,
            vec![
                node(Kind::Tree, &[(Kind::Tree, 2), (Kind::Tree, child)]),
                node(Kind::Commit, &[(Kind::Tree, 4)]),
            ],
        )
    };
    let mut next = VerifiedGraph::from_base(Some(&prefix));
    assert_eq!(
        next.append_range(root(2), Some(&prefix))
            .unwrap_err()
            .kind(),
        io::ErrorKind::FileTooLarge
    );
    next.append_range(root(3), Some(&prefix)).unwrap();
    next.finish_ranges(&[[5; 20]], Some(&prefix)).unwrap();
}

#[test]
fn a_large_flat_directory_still_requires_sorted_unique_tree_entries() {
    let mut bytes = Vec::new();
    for index in 0..50_000 {
        bytes.extend(entry(b"40000", format!("chat-{index:05}").as_bytes(), 1));
    }
    let mut graph = Graph::new(1, Instant::now() + Duration::from_secs(30));
    graph
        .add([2; 20], Kind::Tree, bytes.len() as u64, || Ok(&bytes))
        .unwrap();
    bytes.extend(entry(b"40000", b"chat-49999", 1));
    assert!(
        graph
            .add([3; 20], Kind::Tree, bytes.len() as u64, || Ok(&bytes))
            .is_err()
    );
}

#[test]
fn workspace_merge_keeps_the_published_parent_and_an_independent_file_tip() {
    let mut nodes = [
        node(
            Kind::Commit,
            &[(Kind::Tree, 4), (Kind::Commit, 2), (Kind::Commit, 3)],
        ),
        node(Kind::Commit, &[(Kind::Tree, 4), (Kind::Commit, 3)]),
        node(Kind::Commit, &[(Kind::Tree, 6)]),
        parse_tree(&entry(b"40000", b".situate", 5)).unwrap(),
        parse_tree(
            &[
                b"conversations".as_slice(),
                b"drafts",
                b"plugins",
                b"settings",
            ]
            .map(|name| entry(b"40000", name, 6))
            .concat(),
        )
        .unwrap(),
        parse_tree(b"").unwrap(),
    ];
    nodes[0].shape = Shape::WorkspaceCommit;
    nodes[1].shape = Shape::WorkspaceCommit;
    verify(&nodes, &[[1; 20]]).unwrap();
    nodes[0].edges.swap(1, 2);
    assert!(verify(&nodes, &[[1; 20]]).is_err());
    nodes[0].edges.swap(1, 2);
    nodes[2].edges[0].id = [4; 20];
    assert!(verify(&nodes, &[[1; 20]]).is_err());
    nodes[2].edges[0].id = [6; 20];
    nodes[4] = parse_tree(&entry(b"40000", b"settings", 6)).unwrap();
    assert!(verify(&nodes, &[[1; 20]]).is_err());
}

#[test]
fn a_native_merge_can_be_the_parent_of_a_later_revision() {
    let nodes = [
        node(
            Kind::Commit,
            &[(Kind::Tree, 4), (Kind::Commit, 2), (Kind::Commit, 3)],
        ),
        node(Kind::Commit, &[(Kind::Tree, 4)]),
        node(Kind::Commit, &[(Kind::Tree, 4)]),
        node(Kind::Tree, &[]),
        node(Kind::Commit, &[(Kind::Tree, 4), (Kind::Commit, 1)]),
    ];
    verify(&nodes[..4], &[[1; 20]]).unwrap();
    verify(&nodes, &[[5; 20]]).unwrap();
    assert!(verify(&nodes, &[[1; 20]]).is_err());
}

#[test]
fn shared_tree_edges_count_per_snapshot_but_not_across_commits() {
    let mut nodes = vec![node(Kind::Commit, &[(Kind::Tree, 2)])];
    for id in 3..=17 {
        nodes.push(node(Kind::Tree, &[(Kind::Tree, id), (Kind::Tree, id)]));
    }
    nodes.push(node(Kind::Tree, &[]));
    verify(&nodes, &[[1; 20]]).unwrap();
    nodes.push(node(Kind::Commit, &[(Kind::Tree, 19)]));
    nodes.push(node(Kind::Tree, &[(Kind::Tree, 3), (Kind::Tree, 3)]));
    verify(&nodes, &[[1; 20], [18; 20]]).unwrap();
    nodes[18] = node(Kind::Tree, &[(Kind::Tree, 2), (Kind::Tree, 2)]);
    assert_eq!(
        verify(&nodes, &[[1; 20], [18; 20]]).unwrap_err().kind(),
        io::ErrorKind::FileTooLarge
    );
}

#[test]
fn closure_checks_aggregate_depth_and_root_only_marker_shape() {
    let mut chain = vec![node(Kind::Commit, &[(Kind::Tree, 2)])];
    for id in 3..=66 {
        chain.push(node(Kind::Tree, &[(Kind::Tree, id)]));
    }
    chain.push(node(Kind::Tree, &[]));
    verify(&chain, &[[1; 20]]).unwrap();
    chain[65] = node(Kind::Tree, &[(Kind::Tree, 67)]);
    chain.push(node(Kind::Tree, &[]));
    assert_eq!(
        verify(&chain, &[[1; 20]]).unwrap_err().kind(),
        io::ErrorKind::FileTooLarge
    );

    let mut marker = [
        node(Kind::Commit, &[(Kind::Tree, 2)]),
        parse_tree(&entry(b"40000", b".situate", 3)).unwrap(),
        parse_tree(&entry(b"100644", b"working-method.md", 4)).unwrap(),
        node(Kind::Blob, &[]),
    ];
    verify(&marker, &[[1; 20]]).unwrap();
    let empty_marker = [
        node(Kind::Commit, &[(Kind::Tree, 2)]),
        parse_tree(&entry(b"40000", b".situate", 3)).unwrap(),
        parse_tree(b"").unwrap(),
    ];
    verify(&empty_marker, &[[1; 20]]).unwrap();
    marker[2] = parse_tree(&entry(b"100644", b"layout.json", 4)).unwrap();
    assert!(verify(&marker, &[[1; 20]]).is_err());
}
