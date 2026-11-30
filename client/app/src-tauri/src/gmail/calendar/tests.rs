use super::*;
use crate::gmail::{Call, Connection, requested_scopes};
use serde_json::json;

fn scopes(values: &[&str]) -> BTreeSet<String> {
    values.iter().map(|value| (*value).to_owned()).collect()
}

#[test]
fn calendar_only_and_mixed_permissions_request_the_narrow_scopes() {
    let fixtures = [
        (
            json!(["calendarOwnAvailability"]),
            vec![scope!(".freebusy")],
        ),
        (
            json!(["calendarReadOwnedEvents"]),
            vec![scope!(".events.owned.readonly")],
        ),
        (
            json!([
                "calendarReadOwnedEvents",
                "calendarCreateOwnedEvents",
                "send"
            ]),
            vec![
                "https://www.googleapis.com/auth/gmail.send",
                scope!(".events.owned"),
            ],
        ),
        (
            json!(["calendarCreateAppCalendars", "calendarReadAppEvents"]),
            vec![scope!(".app.created")],
        ),
        (
            json!([
                "calendarReadSharing",
                "calendarEditSharing",
                "calendarReadList"
            ]),
            vec![scope!(".acls"), scope!(".calendarlist.readonly")],
        ),
    ];
    for (input, expected) in fixtures {
        let permissions =
            serde_json::from_value::<BTreeSet<AccountPermission>>(input.clone()).unwrap();
        assert_eq!(requested_scopes(&permissions), expected);
        let serialized = serde_json::to_value(permissions).unwrap();
        for value in input.as_array().unwrap() {
            assert!(serialized.as_array().unwrap().contains(value));
        }
    }
}

#[test]
fn selecting_event_creation_does_not_enable_editing_or_deletion() {
    let requested = BTreeSet::from([AccountPermission::Calendar(
        Permission::CalendarCreateOwnedEvents,
    )]);
    let check = |name, grant: &[&str]| {
        check_access(
            &requested,
            &scopes(grant),
            operation(name).unwrap().permissions,
        )
    };
    let grant = [scope!(".events.owned")];
    assert_eq!(check("createEvent", &grant), Ok(()));
    assert_eq!(
        check("editEvent", &grant),
        Err("native.google.permissionDenied")
    );
    assert_eq!(
        check("deleteEvent", &grant),
        Err("native.google.permissionDenied")
    );
    assert_eq!(
        check("createEvent", &[scope!(".events.owned.readonly")]),
        Err("native.google.permissionDenied")
    );
}

#[test]
fn another_actions_wider_google_grant_cannot_expand_a_narrow_read() {
    let mut requested = BTreeSet::from([
        AccountPermission::Calendar(Permission::CalendarReadOwnedEvents),
        AccountPermission::Calendar(Permission::CalendarCreateEvents),
    ]);
    let grant = scopes(&[scope!(".events.owned.readonly"), scope!(".events")]);
    let read = operation("listEvents").unwrap().permissions;
    assert_eq!(
        check_access(&requested, &grant, read),
        Err("native.google.scopeConflict")
    );
    assert_eq!(
        check_access(
            &requested,
            &scopes(&[scope!(".events.owned.readonly")]),
            read
        ),
        Ok(())
    );
    requested.insert(AccountPermission::Calendar(Permission::CalendarReadEvents));
    assert_eq!(check_access(&requested, &grant, read), Ok(()));
}

#[test]
fn calendar_requests_accept_only_known_paths_parameters_and_operations() {
    let parse = |input| super::parse(json!({"accountId":Uuid::nil(),"input":input}));
    assert!(
        parse(json!({"operation":"getEvent","path":{"calendarId":"primary","eventId":"test-123"}}))
            .is_ok()
    );
    for input in [
        json!({"operation":"getCalendar","path":{"calendarId":".."}}),
        json!({"operation":"getCalendar","path":{"calendarId":"%2e%2e"}}),
        json!({"operation":"getCalendar","path":{"calendarId":"test/../../calendars"}}),
        json!({"operation":"getCalendar","path":{"calendarId":"primary","eventId":"extra"}}),
        json!({"operation":"listEvents","path":{"calendarId":"primary"},"query":{"access_token":"unrelated"}}),
        json!({"operation":"editEvent","path":{"calendarId":"primary","eventId":"test-123"},"body":{"status":"cancelled"}}),
        json!({"operation":"watchEvents","path":{"calendarId":"primary"}}),
    ] {
        assert!(parse(input).is_err());
    }
}

#[test]
fn calendar_checks_require_the_fixture_for_the_specific_operation() {
    let args = json!({"accountId":Uuid::nil(),"input":{"operation":"listCalendars"}});
    let mut responses = std::collections::HashMap::new();
    assert_eq!(
        crate::gmail::fixture_response_for(
            Connection::Google,
            &responses,
            "calendarRequest",
            args.clone()
        ),
        Err("native.gmail.testUnavailable".into())
    );
    responses.insert(
        "POST https://google.situate.invalid/calendar/listCalendars".into(),
        crate::plugin_checks::HttpFixture {
            status: 200,
            body: r#"{"items":[]}"#.into(),
        },
    );
    assert_eq!(
        crate::gmail::fixture_response_for(Connection::Google, &responses, "calendarRequest", args),
        Ok(json!({"items":[]}))
    );
}

#[test]
fn new_permissions_and_requests_are_not_accepted_by_the_legacy_plugin() {
    let args = json!({"id":Uuid::nil(),"permissions":["calendarReadEvents"]});
    assert!(Call::parse(Connection::Google, "authorize", args.clone()).is_ok());
    assert!(Call::parse(Connection::Gmail, "authorize", args).is_err());
    let args = json!({"accountId":Uuid::nil(),"input":{"operation":"listCalendars"}});
    assert!(Call::parse(Connection::Google, "calendarRequest", args.clone()).is_ok());
    assert!(Call::parse(Connection::Gmail, "calendarRequest", args).is_err());
}
