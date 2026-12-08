use std::time::Duration;

use super::*;

fn entry(mode: &[u8], name: &[u8], target: u8) -> Vec<u8> {
    [mode, b" ", name, b"\0", &[target; 20]].concat()
}

fn parse_tree(bytes: &[u8]) -> io::Result<Node> {
    let mut budget = MAX_EDGES;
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
fn only_resolution_commits_can_have_two_parents() {
    const TREE: &str = "tree 0101010101010101010101010101010101010101\n";
    const PARENT: &str = "parent 0202020202020202020202020202020202020202\n";
    const PERSON: &str =
        "author Test <test@example.invalid> 1 +0000\ncommitter Test <test@example.invalid> 1 +0000";
    let parse = |text: String| commit(text.as_bytes(), &mut 4);
    let valid = parse(format!("{TREE}{PARENT}{PERSON}\n\nFixture\n")).unwrap();
    assert_eq!(valid.edges.len(), 2);
    assert_eq!(valid.edges[0].id, [1; 20]);
    assert_eq!(valid.edges[1].id, [2; 20]);
    let side = parse(format!(
        "{TREE}{PARENT}{PARENT}{PERSON}\n\n{ADDITION_MESSAGE}{{}}"
    ))
    .unwrap();
    assert_eq!(side.edges.len(), 3);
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
        marker_shape: false,
    }
}

fn verify(nodes: &[Node], roots: &[Id]) -> io::Result<()> {
    let ids = (0..nodes.len()).map(|i| ([(i + 1) as u8; 20], i)).collect();
    closure(nodes, &ids, roots, Instant::now() + Duration::from_secs(2))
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

#[test]
fn a_resolution_witness_cannot_be_a_parent_even_if_selected_as_a_root() {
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
    assert!(verify(&nodes, &[[1; 20], [5; 20]]).is_err());
}

#[test]
fn shared_tree_edges_count_toward_the_expanded_history_budget() {
    let mut nodes = vec![node(Kind::Commit, &[(Kind::Tree, 2)])];
    for id in 3..=17 {
        nodes.push(node(Kind::Tree, &[(Kind::Tree, id), (Kind::Tree, id)]));
    }
    nodes.push(node(Kind::Tree, &[]));
    verify(&nodes, &[[1; 20]]).unwrap();
    nodes.push(node(Kind::Commit, &[(Kind::Tree, 19)]));
    nodes.push(node(Kind::Tree, &[(Kind::Tree, 3), (Kind::Tree, 3)]));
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
