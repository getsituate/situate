use super::*;

fn vector(name: &str) -> Vec<u8> {
    let hex = include_str!("../../tests/vectors/copy_catalog_v1.txt")
        .lines()
        .find_map(|line| line.strip_prefix(name)?.strip_prefix(' '))
        .unwrap();
    let (pairs, remainder) = hex.as_bytes().as_chunks::<2>();
    assert!(remainder.is_empty());
    pairs
        .iter()
        .map(|p| u8::from_str_radix(std::str::from_utf8(p).unwrap(), 16).unwrap())
        .collect()
}

fn request() -> CopyCatalogRequest {
    CopyCatalogRequest::new(
        AccountScope {
            service: std::array::from_fn(|i| i as u8),
            account: "00112233-4455-4677-8899-aabbccddeeff".parse().unwrap(),
        },
        None,
        2,
    )
    .unwrap()
}

fn uuid(first: u8) -> UuidV4 {
    let mut bytes = [0; 16];
    bytes[0] = first;
    bytes[6] = 0x40;
    bytes[8] = 0x80;
    UuidV4::from_bytes(bytes).unwrap()
}

#[test]
fn action_40_uses_a_null_copy_and_an_array_of_four_field_rows() {
    let request = request();
    let page = CopyCatalogPage {
        rows: vec![CopyCatalogRow {
            copy: "12223242-4252-4272-8292-a2b2c2d2e2f2".parse().unwrap(),
            state: CopyCatalogState::Active {
                tip: [0xdd; 32],
                devices: vec![(
                    "12345678-9abc-4def-8012-3456789abcde".parse().unwrap(),
                    CopyDeviceStatus::Eligible,
                )],
            },
        }],
    };
    assert_eq!(request.encode(), vector("request"));
    assert_eq!(CopyCatalogRequest::decode(&vector("request")), Ok(request));
    assert_eq!(page.encode(request), Ok(vector("page")));
    assert_eq!(CopyCatalogPage::decode(request, &vector("page")), Ok(page));
}

#[test]
fn requires_canonical_request_scope_cursor_and_limit() {
    let input = vector("request");
    let mut variants = Vec::new();
    let mut null_account = input.clone();
    null_account.splice(37..54, [0xf6]);
    variants.push(null_account);
    let mut with_copy = input.clone();
    with_copy.splice(54..55, [0x50].iter().chain(uuid(1).as_bytes()).copied());
    variants.push(with_copy);
    for suffix in [
        &[0xf6, 0][..],
        &[0xf6, 0x18, 129],
        &[0xf6, 0x18, 2],
        &[0x50; 18],
        &[0xf6, 2, 0],
    ] {
        let mut malformed = input[..input.len() - 2].to_vec();
        malformed.extend(suffix);
        variants.push(malformed);
    }
    for malformed in variants {
        assert!(CopyCatalogRequest::decode(&malformed).is_err());
    }
}

#[test]
fn refuses_inconsistent_echoes_partial_rows_and_bad_order() {
    let request = request();
    let page = vector("page");
    for scope in [
        AccountScope {
            account: uuid(1),
            ..request.scope
        },
        AccountScope {
            service: [2; 32],
            ..request.scope
        },
    ] {
        assert!(
            CopyCatalogPage::decode(CopyCatalogRequest::new(scope, None, 2).unwrap(), &page)
                .is_err()
        );
    }
    let decoded = CopyCatalogPage::decode(request, &page).unwrap();
    let after = CopyCatalogRequest::new(request.scope, Some(decoded.rows[0].copy), 2).unwrap();
    assert!(CopyCatalogPage::decode(after, &page).is_err());
    let mut duplicate = page.clone();
    duplicate[57] = 0x82;
    duplicate.extend(&page[58..]);
    assert!(CopyCatalogPage::decode(request, &duplicate).is_err());
    let mut wrong_status = page.clone();
    wrong_status[page.len() - 2] = 2;
    assert!(CopyCatalogPage::decode(request, &wrong_status).is_err());
    assert!(CopyCatalogPage::decode(request, &page[..page.len() - 1]).is_err());
    let mut both = page.clone();
    both.pop();
    both.push(0x50);
    both.extend(uuid(5).as_bytes());
    assert!(CopyCatalogPage::decode(request, &both).is_err());
    let mut no_tip = page.clone();
    no_tip.splice(76..110, [0xf6]);
    assert!(CopyCatalogPage::decode(request, &no_tip).is_err());
    let mut repeated_device = page.clone();
    repeated_device[110] = 0x82;
    repeated_device.splice(
        page.len() - 1..page.len() - 1,
        page[111..page.len() - 1].iter().copied(),
    );
    assert!(CopyCatalogPage::decode(request, &repeated_device).is_err());
}

#[test]
fn enforces_page_and_device_bounds() {
    let request = CopyCatalogRequest::new(request().scope, None, 128).unwrap();
    let devices = (0..64)
        .map(|i| (uuid(i), CopyDeviceStatus::FencedOrRetired))
        .collect();
    let state = CopyCatalogState::Active {
        tip: [0; 32],
        devices,
    };
    let page = CopyCatalogPage {
        rows: (0..128)
            .map(|i| CopyCatalogRow {
                copy: uuid(i),
                state: state.clone(),
            })
            .collect(),
    };
    let bytes = page.encode(request).unwrap();
    assert_eq!(bytes.len(), MAX_COPY_CATALOG_BYTES);
    assert_eq!(CopyCatalogPage::decode(request, &bytes), Ok(page));
    let fewer = CopyCatalogRequest::new(request.scope, None, 127).unwrap();
    assert!(CopyCatalogPage::decode(fewer, &bytes).is_err());
    let mut oversize = bytes;
    oversize.push(0);
    assert_eq!(
        CopyCatalogPage::decode(request, &oversize),
        Err(Error::InvalidLength)
    );
}

#[test]
fn superseded_row_is_only_a_hint_to_a_distinct_uuid() {
    let request = request();
    let mut bytes = vector("page");
    bytes.truncate(76);
    bytes.extend([0xf6, 0x80, 0x50]);
    bytes.extend(uuid(2).as_bytes());
    let page = CopyCatalogPage::decode(request, &bytes).unwrap();
    assert_eq!(
        page.rows[0].state,
        CopyCatalogState::Superseded { successor: uuid(2) }
    );
    assert_eq!(page.encode(request), Ok(bytes.clone()));
    bytes[79..].copy_from_slice(page.rows[0].copy.as_bytes());
    assert!(CopyCatalogPage::decode(request, &bytes).is_err());
}
