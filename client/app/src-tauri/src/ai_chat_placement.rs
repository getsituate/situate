use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

#[derive(Debug, Serialize, Deserialize)]
#[serde(
    tag = "kind",
    rename_all = "snake_case",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub(crate) enum ChatPlacement {
    CurrentPane {},
    ExistingPane {
        tab_id: String,
        pane_id: String,
    },
    NewPane {
        edge: PaneEdge,
        #[serde(skip_serializing_if = "Option::is_none")]
        tab_id: Option<String>,
        #[serde(skip_serializing_if = "Option::is_none")]
        anchor_pane_id: Option<String>,
    },
    NewTab {},
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum PaneEdge {
    Left,
    Right,
    Top,
    Bottom,
}

pub(crate) fn valid_layout_id(value: &str) -> bool {
    !value.is_empty() && value.len() <= 4096 && !value.contains('\0')
}

pub(crate) fn validate(placement: Option<&ChatPlacement>) -> Result<(), String> {
    let valid = match placement {
        Some(ChatPlacement::ExistingPane { tab_id, pane_id }) => {
            valid_layout_id(tab_id) && valid_layout_id(pane_id)
        }
        Some(ChatPlacement::NewPane {
            tab_id,
            anchor_pane_id,
            ..
        }) => {
            tab_id.as_deref().is_none_or(valid_layout_id)
                && anchor_pane_id.as_deref().is_none_or(valid_layout_id)
        }
        _ => true,
    };
    if valid {
        Ok(())
    } else {
        Err("layoutHost.invalidNavigationArguments".into())
    }
}

pub(crate) fn schema() -> Value {
    let id = json!({"type":"string","minLength":1,"maxLength":4096});
    json!({
        "description": "Where to open the new chat. Omit when the request and working context do not call for a particular layout. When placement matters, use inspect_workspace_layout to identify the target. For side-by-side work, split next to the relevant pane (conversationPanes locates this chat); for a separate topic tab, use new_tab. Use current_pane or existing_pane when the new chat should take over a pane; Back restores the previous view. For new_pane, tabId defaults to the active tab and anchorPaneId to the active pane in the target tab. Use exact IDs, not titles. Ask if several targets fit and the choice matters.",
        "oneOf": [
            {"type":"object","additionalProperties":false,"required":["kind"],
             "properties":{"kind":{"const":"current_pane"}}},
            {"type":"object","additionalProperties":false,"required":["kind","tabId","paneId"],
             "properties":{"kind":{"const":"existing_pane"},"tabId":id,"paneId":id}},
            {"type":"object","additionalProperties":false,"required":["kind","edge"],
             "properties":{"kind":{"const":"new_pane"},"edge":{"enum":["left","right","top","bottom"]},"tabId":id,"anchorPaneId":id}},
            {"type":"object","additionalProperties":false,"required":["kind"],
             "properties":{"kind":{"const":"new_tab"}}}
        ]
    })
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct PaneAddress {
    tab_id: String,
    pane_id: String,
}

#[derive(Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum PlacementStatus {
    Opened,
    TargetUnavailable,
    Cancelled,
    Unavailable,
    TabLimit,
    PaneLimit,
    Unconfirmed,
}

#[derive(Deserialize)]
struct PlacementReply {
    status: PlacementStatus,
    destination: Option<PaneAddress>,
}

#[derive(Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ChatPresentation {
    pub(crate) opened: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    destination: Option<PaneAddress>,
    #[serde(skip_serializing_if = "Option::is_none")]
    placement_error: Option<PlacementStatus>,
}

impl ChatPresentation {
    pub(crate) fn from_reply(reply: Result<Value, String>) -> Self {
        match reply
            .ok()
            .and_then(|value| serde_json::from_value::<PlacementReply>(value).ok())
        {
            Some(PlacementReply {
                status: PlacementStatus::Opened,
                destination: Some(destination),
            }) => Self {
                opened: true,
                destination: Some(destination),
                placement_error: None,
            },
            reply => Self {
                placement_error: Some(match reply {
                    Some(reply) if reply.status != PlacementStatus::Opened => reply.status,
                    _ => PlacementStatus::Unconfirmed,
                }),
                ..Self::default()
            },
        }
    }
}
