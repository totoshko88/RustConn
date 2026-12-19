//! Asking the user before an action, through the MCP client.
//!
//! The question goes to the client (Claude Code, Claude Desktop, …), which
//! shows it to the user: the assistant that called the tool cannot answer it.
//! Before protocol 2026-07-28 the server sends the client an elicitation
//! request and waits. From 2026-07-28 on a server may not send requests, so
//! the tool returns an "input required" result instead, and the client calls
//! the tool again with the user's answer and the state the server gave it.
//!
//! That state is a one-off code the server keeps together with what was asked
//! (the command and its hosts, or the connection to open). A call whose
//! arguments differ from what the user confirmed, or that brings a code twice,
//! is refused, so one "yes" never runs something else.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, PoisonError};

use rmcp::model::{
    ElicitRequest, ElicitRequestParams, ElicitResult, ElicitationAction, InputRequest,
    InputRequests, InputRequiredResult, InputResponses, ProtocolVersion,
};
use rmcp::service::{RequestContext, RoleServer};

/// The key of the confirmation in the form and in the client's answers.
const ANSWER: &str = "confirm";

/// Codes kept at most; older ones are dropped, and their calls must ask again.
const MAX_PENDING: usize = 64;

/// What to do with an action.
pub(super) enum Decision {
    /// The user confirmed, or confirmation is off.
    Go,
    /// Return this to the client, which asks the user and calls again.
    Ask(InputRequiredResult),
    /// Do nothing, and tell the assistant why.
    Refused(String),
}

/// The questions asked and not yet answered, by their one-off code.
#[derive(Clone, Default)]
pub(super) struct Pending(Arc<Mutex<HashMap<String, String>>>);

impl Pending {
    fn insert(&self, what: String) -> String {
        let code = uuid::Uuid::new_v4().to_string();
        let mut map = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        if map.len() >= MAX_PENDING {
            map.clear();
        }
        map.insert(code.clone(), what);
        code
    }

    fn take(&self, code: &str) -> Option<String> {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(code)
    }
}

/// Told to the assistant when its client cannot ask the user anything.
const CANNOT_ASK: &str = "RustConn is not running, so it cannot ask the user to \
    confirm this, and this MCP client cannot ask either (it does not support \
    elicitation). Ask the user to open RustConn, then try again: it will ask in its \
    window.";

/// Asks the user whether to do `what`, worded as `question`.
///
/// `state` and `answers` are what the client sent back on a repeated call
/// under protocol 2026-07-28; `what` must be exactly what was asked then.
pub(super) async fn decide(
    pending: &Pending,
    context: &RequestContext<RoleServer>,
    state: Option<String>,
    answers: Option<&InputResponses>,
    question: String,
    what: String,
) -> Decision {
    let can_ask = context
        .client_capabilities()
        .and_then(|caps| caps.elicitation)
        .is_some_and(|elicitation| elicitation.supports_form());
    let requests_forbidden = context
        .protocol_version()
        .is_some_and(|version| version >= ProtocolVersion::V_2026_07_28);

    if let Some(code) = state {
        return match pending.take(&code) {
            Some(asked) if asked == what => verdict(answer_in(answers).as_ref()),
            _ => Decision::Refused(
                "This confirmation is not for this call; call the tool again to ask the user"
                    .to_string(),
            ),
        };
    }
    if !can_ask {
        return Decision::Refused(CANNOT_ASK.to_string());
    }
    if requests_forbidden {
        let mut requests = InputRequests::new();
        requests.insert(
            ANSWER.to_string(),
            InputRequest::Elicitation(ElicitRequest::new(form(question))),
        );
        return Decision::Ask(InputRequiredResult::new(
            Some(requests),
            Some(pending.insert(what)),
        ));
    }
    match context.peer.create_elicitation(form(question)).await {
        Ok(result) => verdict(Some(&result)),
        Err(e) => Decision::Refused(format!("Could not ask the user to confirm: {e}")),
    }
}

/// The confirmation form: one checkbox, off until the user ticks it.
fn form(question: String) -> ElicitRequestParams {
    let schema = serde_json::json!({
        "type": "object",
        "properties": {
            ANSWER: {
                "type": "boolean",
                "title": "Yes, do it",
                "default": false
            }
        },
        "required": [ANSWER]
    });
    ElicitRequestParams::FormElicitationParams {
        meta: None,
        message: question,
        requested_schema: serde_json::from_value(schema)
            .unwrap_or_else(|_| unreachable!("the confirmation schema is valid")),
    }
}

fn answer_in(answers: Option<&InputResponses>) -> Option<ElicitResult> {
    answers
        .and_then(|answers| answers.get(ANSWER))
        .and_then(|value| serde_json::from_value(value.clone()).ok())
}

/// Only an accepted form with the box ticked is a yes.
fn verdict(answer: Option<&ElicitResult>) -> Decision {
    let confirmed = answer.is_some_and(|answer| {
        answer.action == ElicitationAction::Accept
            && answer
                .content
                .as_ref()
                .and_then(|content| content.get(ANSWER))
                .and_then(serde_json::Value::as_bool)
                == Some(true)
    });
    if confirmed {
        Decision::Go
    } else {
        Decision::Refused("The user did not confirm".to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn answer(action: &ElicitationAction, ticked: Option<bool>) -> ElicitResult {
        serde_json::from_value(serde_json::json!({
            "action": action,
            "content": ticked.map(|t| serde_json::json!({ ANSWER: t })),
        }))
        .expect("an elicitation result")
    }

    #[test]
    fn only_an_accepted_ticked_form_confirms() {
        assert!(matches!(
            verdict(Some(&answer(&ElicitationAction::Accept, Some(true)))),
            Decision::Go
        ));
        for refused in [
            answer(&ElicitationAction::Accept, Some(false)),
            answer(&ElicitationAction::Accept, None),
            answer(&ElicitationAction::Decline, Some(true)),
            answer(&ElicitationAction::Cancel, Some(true)),
        ] {
            assert!(matches!(verdict(Some(&refused)), Decision::Refused(_)));
        }
        assert!(matches!(verdict(None), Decision::Refused(_)));
    }

    #[test]
    fn a_code_is_used_once_and_only_for_what_it_asked() {
        let pending = Pending::default();
        let code = pending.insert("run uptime on a".to_string());
        assert_eq!(pending.take(&code).as_deref(), Some("run uptime on a"));
        assert_eq!(pending.take(&code), None);
        assert_eq!(pending.take("made-up"), None);
    }

    #[test]
    fn the_form_schema_is_valid() {
        let ElicitRequestParams::FormElicitationParams {
            requested_schema, ..
        } = form("Run it?".to_string())
        else {
            panic!("a form");
        };
        let json = serde_json::to_value(requested_schema).expect("schema");
        assert_eq!(json["properties"][ANSWER]["type"], "boolean");
    }
}
