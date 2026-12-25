use super::*;

const PATH: &str = "/v1/account/diagnostic-reports";

fn report() -> Value {
    let event = json!({"occurredAt": 23, "event":"runtime.failed", "level":"error", "category":"app", "code":"unknown"});
    json!({
        "id":"a839bd38-d926-49c7-8b2b-20761cf31a32",
        "description":"View stayed blank.",
        "details": {
            "appVersion":"1.0.0", "platform":"macos", "platformVersion":"26.0", "architecture":"aarch64",
            "events":[event], "incidents":[{"occurredAt":23,"source":"script","code":"unknown","count":1,"appVersion":"1.0.0","events":[event]}]
        }
    })
}

#[test]
fn reports_store_once_without_an_account_and_expire() {
    fixture_with_limits(Limits::default(), async |state, url| {
        let app = local_router(state.clone());
        let mut body = report();
        for _ in 0..2 {
            let response = call(&app, PATH, body.clone()).await;
            assert_eq!(response.status(), StatusCode::NO_CONTENT);
        }
        body["description"] = json!("Second description");
        assert_eq!(call(&app, PATH, body).await.status(), StatusCode::CONFLICT);
        let url = url.to_owned();
        blocking(state, move |account| {
            let mut db = fixture_database::connect(&url);
            account.store.expire_reports().unwrap();
            let row = db
                .query_one(
                    "SELECT description, details::text FROM diagnostics.reports",
                    &[],
                )
                .unwrap();
            assert_eq!(row.get::<_, String>(0), report()["description"]);
            assert_eq!(
                serde_json::from_str::<Value>(row.get(1)).unwrap(),
                report()["details"]
            );
            db.execute(
                "UPDATE diagnostics.reports SET received_at = now() - interval '31 days'",
                &[],
            )
            .unwrap();
            account.store.expire_reports().unwrap();
            assert!(
                db.query("SELECT * FROM diagnostics.reports", &[])
                    .unwrap()
                    .is_empty()
            );
            Ok(())
        })
        .await
        .unwrap();
    });
}

#[test]
fn reports_reject_private_fields_and_oversized_requests_without_echoing_input() {
    fixture(async |state| {
        let app = local_router(state);
        let mut body = report();
        body["details"]["events"][0]["message"] = json!("private");
        let response = call(&app, PATH, body).await;
        assert!(response.status().is_client_error());
        assert!(
            to_bytes(response.into_body(), 128)
                .await
                .unwrap()
                .is_empty()
        );
        let mut body = report();
        body["description"] = json!("a".repeat(4001));
        assert_eq!(
            call(&app, PATH, body.clone()).await.status(),
            StatusCode::BAD_REQUEST
        );
        body["description"] = json!("a".repeat(65536));
        assert_eq!(
            call(&app, PATH, body).await.status(),
            StatusCode::PAYLOAD_TOO_LARGE
        );
        let mut body = report();
        body["description"] = json!("");
        body["details"]["incidents"] = json!([]);
        body["details"]["events"] = json!([]);
        assert_eq!(
            call(&app, PATH, body).await.status(),
            StatusCode::NO_CONTENT
        );
    });
}

#[test]
fn a_full_store_accepts_exact_retries_and_recovers_after_expiry() {
    fixture_with_limits(Limits::default(), async |state, url| {
        let app = local_router(state.clone());
        assert_eq!(
            call(&app, PATH, report()).await.status(),
            StatusCode::NO_CONTENT
        );
        let url = url.to_owned();
        blocking(state.clone(), move |_| {
            fixture_database::connect(&url)
                .execute(
                    "INSERT INTO diagnostics.reports (id, received_at, description, details)
                 SELECT gen_random_uuid(), now() - interval '31 days', '', '{}'::jsonb
                 FROM generate_series(1,9999)",
                    &[],
                )
                .unwrap();
            Ok(())
        })
        .await
        .unwrap();
        let mut next = report();
        next["id"] = json!("f09fa38d-2808-4227-b394-863519a15334");
        assert_eq!(
            call(&app, PATH, next.clone()).await.status(),
            StatusCode::TOO_MANY_REQUESTS
        );
        assert_eq!(
            call(&app, PATH, report()).await.status(),
            StatusCode::NO_CONTENT
        );
        blocking(state, |account| {
            account.store.expire_reports().unwrap();
            Ok(())
        })
        .await
        .unwrap();
        assert_eq!(
            call(&app, PATH, next).await.status(),
            StatusCode::NO_CONTENT
        );
    });
}

#[test]
fn reports_extend_a_compatible_store_without_changing_its_marker() {
    let db = fixture_database::TestDatabase::new();
    drop(Store::open(db.url(), true).unwrap());
    let mut pg = fixture_database::connect(db.url());
    let marker = |pg: &mut postgres::Client| {
        pg.query_one("SELECT fingerprint FROM public.store_format", &[])
            .unwrap()
            .get::<_, Vec<u8>>(0)
    };
    let original = marker(&mut pg);
    pg.batch_execute("DROP SCHEMA diagnostics CASCADE").unwrap();
    drop(Store::open_for_service(db.url(), false).unwrap());
    assert_eq!(marker(&mut pg), original);
    drop(Store::open_for_service(db.url(), false).unwrap());
    pg.batch_execute("ALTER TABLE diagnostics.reports ADD COLUMN unexpected text")
        .unwrap();
    assert!(matches!(
        Store::open_for_service(db.url(), false),
        Err(Error::IncompatibleStore)
    ));
}
