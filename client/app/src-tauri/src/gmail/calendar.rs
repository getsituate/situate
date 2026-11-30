use super::{INVALID, Permission as AccountPermission, operations::Request};
use reqwest::{Method, Url};
use serde::Deserialize;
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};
use uuid::Uuid;

const PUBLIC: u8 = 1;
const OWNED: u8 = 2;
const APP: u8 = 4;
const ALL: u8 = 15;

macro_rules! scope {
    ($suffix:literal) => {
        concat!("https://www.googleapis.com/auth/calendar", $suffix)
    };
}

#[cfg(test)]
mod tests;

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq, PartialOrd, Ord, serde::Serialize)]
#[serde(rename_all = "camelCase")]
// Calendar and Gmail permissions share the same serialized list.
#[allow(clippy::enum_variant_names)]
pub(super) enum Permission {
    CalendarOwnAvailability,
    CalendarAvailability,
    CalendarPublicEvents,
    CalendarReadOwnedEvents,
    CalendarCreateOwnedEvents,
    CalendarEditOwnedEvents,
    CalendarDeleteOwnedEvents,
    CalendarReadEvents,
    CalendarCreateEvents,
    CalendarEditEvents,
    CalendarDeleteEvents,
    CalendarReadAppEvents,
    CalendarCreateAppEvents,
    CalendarEditAppEvents,
    CalendarDeleteAppEvents,
    CalendarReadAppCalendars,
    CalendarCreateAppCalendars,
    CalendarEditAppCalendars,
    CalendarDeleteAppCalendars,
    CalendarReadList,
    CalendarAddToList,
    CalendarEditList,
    CalendarRemoveFromList,
    CalendarReadProperties,
    CalendarCreateCalendars,
    CalendarEditProperties,
    CalendarDeleteCalendars,
    CalendarClearPrimary,
    CalendarReadSettings,
    CalendarReadSharing,
    CalendarEditSharing,
}

impl Permission {
    fn grant(self) -> (&'static str, &'static str, u8) {
        use Permission::*;
        match self {
            CalendarOwnAvailability => (scope!(".freebusy"), scope!(".freebusy"), OWNED),
            CalendarAvailability => (scope!(".events.freebusy"), scope!(".events.freebusy"), ALL),
            CalendarPublicEvents => (
                scope!(".events.public.readonly"),
                scope!(".events.public.readonly"),
                PUBLIC,
            ),
            CalendarReadOwnedEvents => (
                scope!(".events.owned.readonly"),
                scope!(".events.owned"),
                OWNED,
            ),
            CalendarCreateOwnedEvents | CalendarEditOwnedEvents | CalendarDeleteOwnedEvents => {
                (scope!(".events.owned"), scope!(".events.owned"), OWNED)
            }
            CalendarReadEvents => (scope!(".events.readonly"), scope!(".events"), ALL),
            CalendarCreateEvents | CalendarEditEvents | CalendarDeleteEvents => {
                (scope!(".events"), scope!(".events"), ALL)
            }
            CalendarReadAppEvents
            | CalendarCreateAppEvents
            | CalendarEditAppEvents
            | CalendarDeleteAppEvents
            | CalendarReadAppCalendars
            | CalendarCreateAppCalendars
            | CalendarEditAppCalendars
            | CalendarDeleteAppCalendars => (scope!(".app.created"), scope!(".app.created"), APP),
            CalendarReadList => (
                scope!(".calendarlist.readonly"),
                scope!(".calendarlist"),
                ALL,
            ),
            CalendarAddToList | CalendarEditList | CalendarRemoveFromList => {
                (scope!(".calendarlist"), scope!(".calendarlist"), ALL)
            }
            CalendarReadProperties => (scope!(".calendars.readonly"), scope!(".calendars"), ALL),
            CalendarCreateCalendars
            | CalendarEditProperties
            | CalendarDeleteCalendars
            | CalendarClearPrimary => (scope!(".calendars"), scope!(".calendars"), ALL),
            CalendarReadSettings => (
                scope!(".settings.readonly"),
                scope!(".settings.readonly"),
                ALL,
            ),
            CalendarReadSharing => (scope!(".acls.readonly"), scope!(".acls"), ALL),
            CalendarEditSharing => (scope!(".acls"), scope!(".acls"), ALL),
        }
    }

    pub(super) fn granted(self, scopes: &BTreeSet<String>) -> bool {
        let (scope, alternative, _) = self.grant();
        scopes.contains(scope) || scopes.contains(alternative)
    }
}

pub(super) fn requested_scopes(
    permissions: &BTreeSet<AccountPermission>,
) -> BTreeSet<&'static str> {
    let grants: Vec<_> = permissions
        .iter()
        .filter_map(|permission| match permission {
            AccountPermission::Calendar(permission) => Some(permission.grant()),
            _ => None,
        })
        .collect();
    let preferred: BTreeSet<_> = grants.iter().map(|(scope, _, _)| *scope).collect();
    grants
        .into_iter()
        .map(|(scope, alternative, _)| {
            if preferred.contains(alternative) {
                alternative
            } else {
                scope
            }
        })
        .collect()
}

pub(super) fn check_access(
    requested: &BTreeSet<AccountPermission>,
    scopes: &BTreeSet<String>,
    options: &[Permission],
) -> Result<(), &'static str> {
    let (mut token, mut selected) = (0, 0);
    for permission in options.iter().copied().filter(|p| p.granted(scopes)) {
        let (_, _, audience) = permission.grant();
        token |= audience;
        if requested.contains(&AccountPermission::Calendar(permission)) {
            selected |= audience;
        }
    }
    // Google applies the entire token to the request, not just the scope for the chosen action.
    if scopes.contains(scope!("")) || scopes.contains(scope!(".readonly")) {
        token |= ALL;
    }
    if selected == 0 {
        return Err("native.google.permissionDenied");
    }
    if token & !selected != 0 {
        return Err("native.google.scopeConflict");
    }
    Ok(())
}

struct Operation {
    method: Method,
    path: &'static str,
    permissions: &'static [Permission],
    query: &'static [&'static str],
    body: bool,
}

fn operation(name: &str) -> Option<Operation> {
    use Permission::*;
    const PAGE: &[&str] = &["maxResults", "pageToken", "syncToken"];
    const PAGED_EVENTS: &[&str] = &[
        "eventTypes",
        "iCalUID",
        "maxAttendees",
        "maxResults",
        "orderBy",
        "pageToken",
        "q",
        "showDeleted",
        "singleEvents",
        "syncToken",
        "timeMax",
        "timeMin",
        "timeZone",
        "updatedMin",
    ];
    const GET_EVENT: &[&str] = &["maxAttendees", "timeZone"];
    const WRITE_EVENT: &[&str] = &[
        "conferenceDataVersion",
        "sendUpdates",
        "supportsAttachments",
    ];
    const READ_EVENTS: &[Permission] = &[
        CalendarPublicEvents,
        CalendarReadOwnedEvents,
        CalendarReadEvents,
        CalendarReadAppEvents,
    ];
    const CREATE_EVENTS: &[Permission] = &[
        CalendarCreateOwnedEvents,
        CalendarCreateEvents,
        CalendarCreateAppEvents,
    ];
    const EDIT_EVENTS: &[Permission] = &[
        CalendarEditOwnedEvents,
        CalendarEditEvents,
        CalendarEditAppEvents,
    ];
    const DELETE_EVENTS: &[Permission] = &[
        CalendarDeleteOwnedEvents,
        CalendarDeleteEvents,
        CalendarDeleteAppEvents,
    ];
    macro_rules! op {
        ($method:ident $path:literal, $permissions:expr $(, $query:expr)? $(; $body:literal)?) => {
            Operation { method: Method::$method, path: $path, permissions: $permissions, query: op!(@query $($query)?), body: op!(@body $($body)?) }
        };
        (@query $query:expr) => { $query };
        (@query) => { &[] };
        (@body $body:literal) => { $body };
        (@body) => { false };
    }
    Some(match name {
        "queryAvailability" => {
            op!(POST "freeBusy", &[CalendarOwnAvailability, CalendarAvailability]; true)
        }
        "listEvents" => op!(GET "calendars/{calendarId}/events", READ_EVENTS, PAGED_EVENTS),
        "getEvent" => op!(GET "calendars/{calendarId}/events/{eventId}", READ_EVENTS, GET_EVENT),
        "listEventInstances" => {
            op!(GET "calendars/{calendarId}/events/{eventId}/instances", READ_EVENTS, &["maxAttendees", "maxResults", "originalStart", "pageToken", "showDeleted", "timeMax", "timeMin", "timeZone"])
        }
        "createEvent" => {
            op!(POST "calendars/{calendarId}/events", CREATE_EVENTS, WRITE_EVENT; true)
        }
        "importEvent" => {
            op!(POST "calendars/{calendarId}/events/import", CREATE_EVENTS, &["conferenceDataVersion", "supportsAttachments"]; true)
        }
        "quickAddEvent" => {
            op!(POST "calendars/{calendarId}/events/quickAdd", CREATE_EVENTS, &["sendUpdates", "text"])
        }
        "editEvent" => {
            op!(PATCH "calendars/{calendarId}/events/{eventId}", EDIT_EVENTS, WRITE_EVENT; true)
        }
        "moveEvent" => {
            op!(POST "calendars/{calendarId}/events/{eventId}/move", &[CalendarEditOwnedEvents, CalendarEditEvents], &["destination", "sendUpdates"])
        }
        "deleteEvent" => {
            op!(DELETE "calendars/{calendarId}/events/{eventId}", DELETE_EVENTS, &["sendUpdates"])
        }
        "listCalendars" => {
            op!(GET "users/me/calendarList", &[CalendarReadList], &["maxResults", "minAccessRole", "pageToken", "showDeleted", "showHidden", "syncToken"])
        }
        "getCalendarListEntry" => {
            op!(GET "users/me/calendarList/{calendarId}", &[CalendarReadList])
        }
        "addCalendarToList" => {
            op!(POST "users/me/calendarList", &[CalendarAddToList], &["colorRgbFormat"]; true)
        }
        "editCalendarListEntry" => {
            op!(PATCH "users/me/calendarList/{calendarId}", &[CalendarEditList], &["colorRgbFormat"]; true)
        }
        "removeCalendarFromList" => {
            op!(DELETE "users/me/calendarList/{calendarId}", &[CalendarRemoveFromList])
        }
        "getCalendar" => {
            op!(GET "calendars/{calendarId}", &[CalendarReadAppCalendars, CalendarReadProperties])
        }
        "createCalendar" => {
            op!(POST "calendars", &[CalendarCreateAppCalendars, CalendarCreateCalendars]; true)
        }
        "editCalendar" => {
            op!(PATCH "calendars/{calendarId}", &[CalendarEditAppCalendars, CalendarEditProperties]; true)
        }
        "deleteCalendar" => {
            op!(DELETE "calendars/{calendarId}", &[CalendarDeleteAppCalendars, CalendarDeleteCalendars])
        }
        "clearPrimaryCalendar" => op!(POST "calendars/primary/clear", &[CalendarClearPrimary]),
        "listSettings" => op!(GET "users/me/settings", &[CalendarReadSettings], PAGE),
        "getSetting" => op!(GET "users/me/settings/{setting}", &[CalendarReadSettings]),
        "listSharing" => {
            op!(GET "calendars/{calendarId}/acl", &[CalendarReadSharing], &["maxResults", "pageToken", "showDeleted", "syncToken"])
        }
        "getSharing" => op!(GET "calendars/{calendarId}/acl/{ruleId}", &[CalendarReadSharing]),
        "addSharing" => {
            op!(POST "calendars/{calendarId}/acl", &[CalendarEditSharing], &["sendNotifications"]; true)
        }
        "editSharing" => {
            op!(PATCH "calendars/{calendarId}/acl/{ruleId}", &[CalendarEditSharing], &["sendNotifications"]; true)
        }
        "removeSharing" => {
            op!(DELETE "calendars/{calendarId}/acl/{ruleId}", &[CalendarEditSharing])
        }
        _ => return None,
    })
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Call {
    account_id: Uuid,
    input: Input,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Input {
    operation: String,
    #[serde(default)]
    path: BTreeMap<String, String>,
    #[serde(default)]
    query: BTreeMap<String, Value>,
    body: Option<Value>,
}

pub(super) fn parse(args: Value) -> Result<(Uuid, Request), String> {
    let Call { account_id, input } = serde_json::from_value::<Call>(args).map_err(|_| INVALID)?;
    let Input {
        operation: name,
        mut path,
        query,
        body,
    } = input;
    let spec = operation(&name).ok_or(INVALID)?;
    let mut url =
        Url::parse("https://www.googleapis.com/calendar/v3/").expect("fixed Calendar URL");
    {
        let mut parts = url
            .path_segments_mut()
            .expect("Calendar URL is hierarchical");
        parts.pop_if_empty();
        for part in spec.path.split('/') {
            if let Some(key) = part.strip_prefix('{').and_then(|s| s.strip_suffix('}')) {
                let segment = path.remove(key).ok_or(INVALID)?;
                if segment.is_empty()
                    || segment.len() > 1024
                    || matches!(segment.as_str(), "." | "..")
                    || segment
                        .chars()
                        .any(|c| c.is_control() || matches!(c, '/' | '\\' | '%'))
                {
                    return Err(INVALID.into());
                }
                parts.push(&segment);
            } else {
                parts.push(part);
            }
        }
    }
    if !path.is_empty()
        || spec.body != body.is_some()
        || body
            .as_ref()
            .is_some_and(|v| !v.is_object() || v.to_string().len() > 1024 * 1024)
        || (name == "editEvent" && body.as_ref().is_some_and(|v| v["status"] == "cancelled"))
    {
        return Err(INVALID.into());
    }
    for (key, value) in query {
        if !spec.query.contains(&key.as_str()) {
            return Err(INVALID.into());
        }
        let values = match value {
            Value::Array(values) if key == "eventTypes" && (1..=10).contains(&values.len()) => {
                values
            }
            value => vec![value],
        };
        for value in values {
            let value = match value {
                Value::String(value)
                    if !value.is_empty()
                        && value.len() <= 4096
                        && !value.chars().any(char::is_control) =>
                {
                    value
                }
                Value::Bool(_) | Value::Number(_) => value.to_string(),
                _ => return Err(INVALID.into()),
            };
            url.query_pairs_mut().append_pair(&key, &value);
        }
    }
    Ok((
        account_id,
        Request::calendar(spec.permissions, spec.method, url, body, &name),
    ))
}
