use super::*;
use tokio::sync::oneshot;

#[test]
fn scheduled_agent_distinguishes_confirmed_failure_from_interruption() {
    use situate_agent::Phase;
    use situate_core::plugins::scheduling::store::Status;
    assert_eq!(
        scheduled_agent_status(Phase::Interrupted, true, false),
        Status::Failed
    );
    assert_eq!(
        scheduled_agent_status(Phase::Interrupted, false, false),
        Status::Unknown
    );
    assert_eq!(
        scheduled_agent_status(Phase::Interrupted, true, true),
        Status::Unknown
    );
    assert_eq!(
        scheduled_agent_status(Phase::PersistenceFailed, true, false),
        Status::Unknown
    );
    assert_eq!(
        scheduled_agent_status(Phase::Idle, false, false),
        Status::Completed
    );
}

#[test]
fn only_strict_providers_reject_chat_tool_registration() {
    let service = Definitions {
        tools: vec![
            json!({"name":"read","description":"Read the fixture","parameters":{"type":"object"}}),
        ],
        exports: vec!["read".into()],
        ..Definitions::default()
    };
    assert!(validate_provider_tools(&json!({"schemaVersion":3,"kind":"tool"}), &service).is_ok());
    let strict = json!({"schemaVersion":3,"kind":"connection"});
    assert_eq!(
        validate_provider_tools(&strict, &service),
        Err("plugins.providerContributions")
    );
    assert!(
        validate_provider_tools(
            &strict,
            &Definitions {
                tools: vec![],
                ..service
            }
        )
        .is_ok()
    );
}

#[test]
fn check_failures_are_negative_evidence_while_authorization_errors_remain_errors() {
    let failed = check_result(Err(ToolOutcome::Completed(ToolResult::json(
        json!({"isError":true,"error":"plugins.checkAssertionFailed"}),
    ))))
    .unwrap();
    assert_eq!(
        failed,
        json!({"passed":false,"assertions":0,"assertionsKnown":false,"error":"plugins.checkAssertionFailed"})
    );
    assert_eq!(
        check_result(Err(disconnected(1, vec![]))).unwrap(),
        json!({"passed":false,"assertions":0,"assertionsKnown":false,"error":UNAVAILABLE,"observations":[],"observationsTruncated":false})
    );
    assert_eq!(
        check_result(Err(ToolOutcome::Failed(CANCELLED.into()))),
        Err(CANCELLED.into())
    );
    assert!(check_result(Ok(json!({"passed":true,"assertions":0}))).is_err());
    assert_eq!(
        check_result(Ok(json!({"passed":true,"assertions":2}))).unwrap(),
        json!({"passed":true,"assertions":2})
    );
}

#[test]
fn check_results_preserve_failed_comparisons_and_completed_assertions() {
    let outcome = json!({"passed":false,"assertions":2,"error":"plugins.checkAssertionFailed",
        "failure":{"assertion":3,"operator":"equal","actual":"2","expected":"3"},
        "observations":[{"operation":"filesList","result":{"completed":true},"error":null}],
        "images":[{"mimeType":"image/png","data":"synthetic"}]});
    assert_eq!(check_result(Ok(outcome.clone())).unwrap(), outcome);
    for invalid in [
        json!({"passed":false,"assertions":-1}),
        json!({"passed":false,"assertions":4294967296_u64}),
        json!({"passed":false,"assertions":0,"failure":{"assertion":1,"operator":"equal","actual":"2","expected":"3","extra":"private"}}),
        json!({"passed":false,"assertions":0,"failure":{"assertion":1,"operator":"equal","actual":"x".repeat(4097),"expected":"3"}}),
    ] {
        assert!(check_result(Ok(invalid)).is_err());
    }
}

#[test]
fn check_exceptions_do_not_claim_an_unavailable_runtime_or_expose_text() {
    let failed = check_result(Err(ToolOutcome::Completed(ToolResult::json(
        json!({"error":"synthetic-private-payload","observations":[{"operation":"read","result":{"completed":true}}]}),
    )))).unwrap();
    assert_eq!(failed["error"], "plugins.checkFailed");
    assert_eq!(failed["assertionsKnown"], false);
    assert_eq!(
        failed["observations"],
        json!([{"operation":"read","result":{"completed":true}}])
    );
    assert!(!failed.to_string().contains("synthetic-private-payload"));
    assert_eq!(check_error(&json!(UNAVAILABLE)), UNAVAILABLE);
    assert_eq!(
        check_error(&json!("plugins.checkTypeError")),
        "plugins.checkTypeError"
    );
    let mut generation = generation();
    generation.test_id = Some("trial".into());
    generation
        .fail_initialization(&json!("private factory exception"))
        .unwrap();
    assert!(
        matches!(&*generation.ready.lock().unwrap(), Some(Err(code)) if code == "plugins.checkFailed")
    );
}

#[test]
fn disconnected_checks_retain_a_bounded_tail_of_observations() {
    let observations = (0..40)
        .map(|index| json!({"requestId":index,"operation":"read","result":{"completed":true}}))
        .collect();
    let result = check_result(Err(disconnected(1, observations))).unwrap();
    assert_eq!(result["observations"].as_array().unwrap().len(), 32);
    assert_eq!(result["observations"][0]["requestId"], 8);
    assert_eq!(result["observationsTruncated"], true);
    assert_eq!(result["assertionsKnown"], false);
}

fn dependency_receipt(plugin: &str, export: &str, outcome: ToolOutcome) -> Value {
    let request = json!({"operation":"dependenciesInvoke","pluginId":plugin,"exportName":export,"args":{"secret":"private payload"}});
    let failure = HostFailure::dependency(&request, outcome);
    let mut receipt = observation("1", &request, &Err(failure.error));
    failure.dependency.unwrap().record(&mut receipt);
    receipt
}

#[test]
fn the_host_accepts_only_declared_public_error_codes() {
    for codes in [
        json!(["bad code"]),
        json!(["a", "a"]),
        json!([""]),
        json!(["a".repeat(65)]),
        json!(["native.plugins.smtpFailed"]),
        json!((0..65).map(|i| format!("code{i}")).collect::<Vec<_>>()),
    ] {
        let service: Definitions =
            serde_json::from_value(json!({"tools": [], "exports": [], "errorCodes": codes}))
                .unwrap();
        assert!(validate_definitions(&service).is_err());
    }
    let service = Definitions::default();
    assert_eq!(
        service.declared_error(&json!({"pluginCode":"privateValue"})),
        None
    );
}

#[test]
fn nested_mail_failure_preserves_the_declaring_export_but_not_its_payload() {
    let service: Definitions = serde_json::from_value(json!({
        "tools":[],"exports":["replyThread"],"errorCodes":["inboxMembershipUnconfirmed"]
    }))
    .unwrap();
    validate_definitions(&service).unwrap();
    let mut mail = InvocationState {
        plugin_code: service.declared_error(&json!({"pluginCode":"inboxMembershipUnconfirmed"})),
        ..Default::default()
    };
    mail.observe(observation(
        "get",
        &json!({"operation":"dependenciesInvoke","pluginId":"transport"}),
        &Ok(json!({"body":"private message"})),
    ));
    let mut receipt = dependency_receipt(
        "mail",
        "replyThread",
        ToolOutcome::Completed(mail.failed_result("native.plugins.hostFailed")),
    );
    for i in 0..10 {
        let mut caller = InvocationState::default();
        caller.observe(receipt);
        let error = caller.observed_failure().unwrap();
        receipt = dependency_receipt(
            &format!("consumer{i}"),
            "read",
            ToolOutcome::Completed(caller.failed_result(&error)),
        );
        assert_eq!(receipt["error"], DEPENDENCY_FAILED);
        assert_eq!(receipt["outcome"], "unknown");
        assert!(!receipt.to_string().contains("private"));
        if i == 0 {
            assert_eq!(
                receipt["dependencyChain"],
                json!([
                    {"pluginId":"consumer0","exportName":"read"},
                    {"pluginId":"mail","exportName":"replyThread","code":"inboxMembershipUnconfirmed"}
                ])
            );
        }
    }
    let chain = receipt["dependencyChain"].as_array().unwrap();
    assert_eq!(chain.len(), 8);
    assert_eq!(chain[0]["pluginId"], "consumer9");
    assert_eq!(chain[7]["code"], "inboxMembershipUnconfirmed");
    assert_eq!(chain[7]["intermediateCallsOmitted"], true);
}

#[test]
fn the_propagated_request_selects_the_cause_not_the_first_matching_error() {
    let mut state = InvocationState::default();
    for (id, name) in [("1", "list"), ("2", "read")] {
        let mut receipt = dependency_receipt(
            "mail",
            name,
            ToolOutcome::Completed(InvocationState::default().failed_result(UNAVAILABLE)),
        );
        receipt["requestId"] = json!(id);
        state.observe(receipt);
    }
    for (id, expected) in [
        (Some(2), Some("read")),
        (Some(1), Some("list")),
        (None, None),
        (Some(3), None),
    ] {
        state.failed_request_id = id;
        let result = state.failed_result(&state.observed_failure().unwrap());
        let outer = dependency_receipt("digest", "prepare", ToolOutcome::Completed(result));
        assert_eq!(outer["dependencyChain"][1]["exportName"].as_str(), expected);
    }
}

#[test]
fn gmail_authorization_after_a_write_reports_the_unknown_effect_to_the_model() {
    let error = "native.gmail.permissionsRequired";
    let mut service = InvocationState::default();
    service.observe(observation(
        "write",
        &json!({"operation":"write"}),
        &Ok(json!({"revision":"saved"})),
    ));
    service.observe(observation(
        "gmail",
        &json!({"operation":"gmailInvoke"}),
        &Err(error.into()),
    ));
    let mut caller = InvocationState::default();
    caller.observe(dependency_receipt(
        "mail",
        "prepare",
        ToolOutcome::Completed(service.failed_result(error)),
    ));
    let result = caller.failed_result(&caller.observed_failure().unwrap());
    let api = "openai-responses";
    let request = crate::ai_protocol::build_request(api, &json!({"api":api,"id":"synthetic","provider":"openai"}), "off", &[
        json!({"role":"assistant","content":[{"type":"toolCall","id":"call","name":"digest","arguments":{}}]}),
        json!({"role":"toolResult","toolCallId":"call","toolName":"digest","content":result.content,"isError":true})
    ], &[], None).unwrap();
    let output: Value =
        serde_json::from_str(request.body["input"][1]["output"].as_str().unwrap()).unwrap();
    assert_eq!(output["error"], error);
    let receipt = &output["observations"][0];
    assert_eq!(receipt["outcome"], "unknown");
    assert_eq!(receipt["uncertain"], true);
    assert_eq!(
        receipt["dependencyChain"],
        json!([{"pluginId":"mail","exportName":"prepare"}])
    );
}

#[test]
fn a_rejection_requires_host_evidence_and_cannot_hide_a_previous_write() {
    let code = "native.plugins.smtpFailed";
    let request = json!({"operation":"dependenciesInvoke","pluginId":"mail","exportName":"send"});
    let reply = |state: &InvocationState| {
        HostFailure::dependency(&request, ToolOutcome::Completed(state.failed_result(code)))
            .view_reply()
            .unwrap()
    };
    let mut state = InvocationState::default();
    assert_eq!(reply(&state)["effect"], "unknown");
    let send = json!({"operation":"protocol","protocol":"outbox","request":{"action":"command"}});
    state.observe(observation("send", &send, &Err(code.to_owned())));
    assert_eq!(
        reply(&state),
        json!({
            "outcome":"dependencyFailed","effect":"failed","error":code,
            "dependencyChain":[{"pluginId":"mail","exportName":"send"}]
        })
    );
    state.observe(observation(
        "write",
        &json!({"operation":"write"}),
        &Err(UNAVAILABLE.into()),
    ));
    assert_eq!(reply(&state)["effect"], "unknown");
}

#[test]
fn a_failed_export_is_not_an_outage_or_a_disclosed_exception() {
    let state = InvocationState::default();
    let error = worker_error(&json!("private exception"));
    let receipt = dependency_receipt(
        "mail",
        "replyThread",
        ToolOutcome::Completed(state.failed_result(&error)),
    );
    assert_eq!(receipt["error"], DEPENDENCY_FAILED);
    assert_eq!(receipt["outcome"], "none");
    assert_eq!(receipt["uncertain"], false);
    assert_eq!(
        receipt["dependencyChain"],
        json!([{"pluginId":"mail","exportName":"replyThread"}])
    );
    let mut caller = InvocationState::default();
    caller.observe(receipt);
    let surfaced = caller.host_error_preventing_result(None).unwrap();
    assert_eq!(surfaced, DEPENDENCY_FAILED);
    let failed = caller.failed_result(&surfaced);
    assert!(
        !failed.content[0]["text"]
            .as_str()
            .unwrap()
            .contains("private")
    );
    assert_eq!(
        invocation_error(ToolOutcome::Completed(failed)),
        DEPENDENCY_FAILED
    );
    for failure in [unavailable_before_dispatch(), disconnected(1, vec![])] {
        let receipt = dependency_receipt("mail", "replyThread", failure);
        assert_eq!(receipt["error"], UNAVAILABLE);
        assert_eq!(receipt["uncertain"], true);
    }
}

#[test]
fn an_export_failure_never_erases_an_earlier_effect() {
    for previous in [Ok(json!({"revision":"saved"})), Err(UNAVAILABLE.to_owned())] {
        let mut state = InvocationState::default();
        state.observe(observation(
            "write",
            &json!({"operation":"write"}),
            &previous,
        ));
        for _ in 0..150 {
            state.observe(observation(
                "read",
                &json!({"operation":"read"}),
                &Ok(Value::Null),
            ));
        }
        let receipt = dependency_receipt(
            "mail",
            "prepare",
            ToolOutcome::Completed(state.failed_result(UNAVAILABLE)),
        );
        assert_eq!(receipt["outcome"], "unknown");
        assert_eq!(receipt["uncertain"], true);
    }
}

#[test]
fn a_gmail_response_failure_survives_nested_invocation_without_losing_uncertainty() {
    let request = json!({"operation":"dependenciesInvoke","pluginId":"situate-gmail"});
    let error = r#"{"key":"native.gmail.apiOutcomeUnknown","params":{"status":503,"reason":"backendError"}}"#;
    let outcome = Err(error.into());
    let receipt = observation("1", &request, &outcome);
    assert_eq!(receipt["uncertain"], true);
    assert_eq!(
        ledger_receipt(&request, &outcome),
        json!({"success":false,"uncertain":true,"code":"native.gmail.apiOutcomeUnknown","statusCode":503})
    );
    let mut state = InvocationState::default();
    state.observations.push(receipt);
    let surfaced = state.host_error_preventing_result(None).unwrap();
    let result = state.failed_result(&surfaced);
    assert_eq!(result.content[0]["text"], error);
    assert_eq!(invocation_error(ToolOutcome::Completed(result)), error);
    assert!(
        gmail_error(&json!(
            r#"{"key":"native.gmail.apiFailed","params":{"status":403,"reason":"private-mail-id"}}"#
        ))
        .is_none()
    );
}

#[test]
fn a_native_gmail_dependency_failure_surfaces_its_localized_code() {
    let request = json!({"operation":"dependenciesInvoke","pluginId":"situate-gmail"});
    let mut state = InvocationState::default();
    state.observations.push(observation(
        "1",
        &request,
        &Err("native.gmail.notARegisteredKey".into()),
    ));
    assert_eq!(
        state.host_error_preventing_result(None).as_deref(),
        Some(UNAVAILABLE)
    );
    state.observations.push(observation(
        "2",
        &request,
        &Err("native.gmail.invalidOperation".into()),
    ));
    assert_eq!(
        state.host_error_preventing_result(None).as_deref(),
        Some("native.gmail.invalidOperation")
    );
    assert_eq!(state.host_error_preventing_result(Some("fixture")), None);
    let result = state.failed_result(&state.host_error_preventing_result(None).unwrap());
    assert!(result.is_error);
    assert_eq!(result.details["observations"].as_array().unwrap().len(), 2);
    assert_eq!(
        result.content,
        vec![json!({"type":"text","text":"native.gmail.invalidOperation"})]
    );
}

#[test]
fn a_later_smtp_rejection_does_not_hide_unconfirmed_writes_or_token_rotation() {
    let rejected = observation(
        "2",
        &json!({"operation":"protocol","protocol":"outbox","request":{"action":"send"}}),
        &Err("native.plugins.smtpFailed".into()),
    );
    for operation in ["http", "socketWrite"] {
        let prior = observation(
            "1",
            &json!({"operation":operation,"method":"POST"}),
            &Err("native.plugins.networkFailed".into()),
        );
        let mut state = InvocationState {
            observations: vec![prior, rejected.clone()],
            ..Default::default()
        };
        for _ in 0..2 {
            let code = state.host_error_preventing_result(None).unwrap();
            assert_eq!(code, "native.plugins.networkFailed");
            assert!(uncertain(
                &json!({"operation":"dependenciesInvoke","pluginId":"client"}),
                &Err(code)
            ));
            state.observations.reverse();
        }
    }
    for (group, action, method, code) in [
        (
            "outbox",
            "finishSendStream",
            "",
            "native.plugins.protocolTimeout",
        ),
        (
            "http",
            "openDownload",
            "PUT",
            "native.plugins.httpUncertain",
        ),
        (
            "http",
            "openDownload",
            "GET",
            "native.plugins.oauthRefreshUncertain",
        ),
        (
            "imap",
            "fetchRaw",
            "",
            "native.plugins.oauthRefreshUncertain",
        ),
    ] {
        let request = json!({"operation":"protocol","protocol":group,"request":{"action":action,"input":{"method":method}}});
        let first = observation("1", &request, &Err(code.to_owned()));
        assert_eq!(first["uncertain"], true);
        let mut state = InvocationState {
            observations: vec![first],
            ..Default::default()
        };
        assert_eq!(
            state.host_error_preventing_result(None).as_deref(),
            Some(code)
        );
        state.observations.push(rejected.clone());
        let propagated = invocation_error(ToolOutcome::Completed(
            state.failed_result(&state.host_error_preventing_result(None).unwrap()),
        ));
        assert_eq!(propagated, code);
        assert!(uncertain(
            &json!({"operation":"dependenciesInvoke","pluginId":"client"}),
            &Err(propagated)
        ));
    }
}

#[test]
fn delivery_errors_reach_views_and_consumers_even_if_a_service_catches_them() {
    for code in ["native.plugins.smtpUncertain", "native.plugins.smtpFailed"] {
        let mut failure = code.to_owned();
        for request in [
            json!({"operation":"protocol","protocol":"outbox","request":{"action":"send"}}),
            json!({"operation":"dependenciesInvoke","pluginId":"mail"}),
        ] {
            let state = InvocationState {
                observations: vec![observation("send", &request, &Err(failure))],
                ..Default::default()
            };
            let caught = state.host_error_preventing_result(None).unwrap();
            assert_eq!(caught, code);
            assert_eq!(state.observed_failure().as_deref(), Some(code));
            failure = invocation_error(ToolOutcome::Completed(state.failed_result(&caught)));
            assert_eq!(failure, code);
        }
    }
    assert_eq!(
        invocation_error(ToolOutcome::Completed(
            InvocationState::default().failed_result("private-synthetic")
        )),
        UNAVAILABLE
    );
}

#[test]
fn a_service_can_recover_from_a_failed_http_read_but_not_hide_an_uncertain_write() {
    let mut state = InvocationState::default();
    for method in ["GET", "REPORT", "SEARCH", "PUT"] {
        let request = json!({"operation":"protocol","protocol":"http","request":{"action":"openDownload","input":{"method":method}}});
        state.observations.push(observation(
            "http",
            &request,
            &Err(if method == "PUT" {
                "native.plugins.httpUncertain"
            } else {
                CANCELLED
            }
            .into()),
        ));
        assert_eq!(
            state.host_error_preventing_result(None).is_some(),
            method == "PUT"
        );
    }
}

#[test]
fn read_failures_are_recoverable_without_erasing_uncertain_effects() {
    let mut state = InvocationState::default();
    for request in [
        json!({"operation":"socketRead"}),
        json!({"operation":"protocol","protocol":"websocket","request":{"action":"receive"}}),
        json!({"operation":"protocol","protocol":"http","request":{"action":"openDownload","input":{"method":"GET"}}}),
        json!({"operation":"protocol","protocol":"http","request":{"action":"read"}}),
        json!({"operation":"protocol","protocol":"http","request":{"action":"openDownload","input":{"method":"POST"}}}),
    ] {
        let error = Err("native.plugins.networkFailed".into());
        assert_eq!(ledger_receipt(&request, &error)["uncertain"], false);
        state.observe(observation("read", &request, &error));
    }
    assert_eq!(state.host_error_preventing_result(None), None);
    let send = json!({"operation":"protocol","protocol":"websocket","request":{"action":"send"}});
    state.observe(observation(
        "send",
        &send,
        &Err("native.plugins.networkFailed".into()),
    ));
    state.observe(observation(
        "read",
        &json!({"operation":"socketRead"}),
        &Err(CANCELLED.into()),
    ));
    assert_eq!(
        state.host_error_preventing_result(None).as_deref(),
        Some("native.plugins.networkFailed")
    );
}

#[test]
fn a_mailbox_read_cannot_clear_an_unconfirmed_mailbox_write() {
    for (protocol, action, error) in [
        ("imap", "command", "native.plugins.imapUncertain"),
        ("pop3", "quit", "native.plugins.pop3Uncertain"),
    ] {
        let request =
            json!({"operation":"protocol","protocol":protocol,"request":{"action":action}});
        let mut state = InvocationState::default();
        for failure in [error, CANCELLED] {
            let receipt = observation("write", &request, &Err(failure.to_owned()));
            assert_eq!(receipt["uncertain"], true);
            state.observe(receipt);
        }
        let read = json!({"operation":"protocol","protocol":protocol,"request":{"action":"next"}});
        state.observe(observation("read", &read, &Ok(Value::Null)));
        assert_eq!(
            state.host_error_preventing_result(None).as_deref(),
            Some(error)
        );
    }
}

#[test]
fn recoverable_read_errors_allow_fallback_without_hiding_uncertain_effects() {
    let mut state = InvocationState::default();
    for (protocol, action, error) in [
        ("pop3", "top", "native.plugins.pop3Rejected"),
        ("imap", "command", "native.plugins.protocolTimeout"),
        ("oauth", "discover", "native.plugins.oauthFailed"),
        ("oauth", "introspect", CANCELLED),
    ] {
        let request = json!({"operation":"protocol","protocol":protocol,"request":{"action":action,"input":{"command":{"write":false}}}});
        let receipt = observation("read", &request, &Err(error.into()));
        assert_eq!(receipt["uncertain"], false);
        state.observe(receipt);
        assert_eq!(state.host_error_preventing_result(None), None);
        assert!(uncertain(
            &request,
            &Err("native.plugins.oauthRefreshUncertain".into())
        ));
    }
    let request = json!({"operation":"protocol","protocol":"pop3","request":{"action":"dele"}});
    state.observe(observation(
        "write",
        &request,
        &Err("native.plugins.pop3Rejected".into()),
    ));
    assert!(state.host_error_preventing_result(None).is_some());
}

#[test]
fn failed_lease_setup_after_an_http_write_reports_uncertainty_to_the_caller() {
    let request = json!({"operation":"connection","request":{"action":"ready"},"httpWrite":true});
    let failure = normalize_host_outcome(&request, Err("native.plugins.protocolTimeout".into()));
    assert_eq!(ledger_receipt(&request, &failure)["uncertain"], true);
    let mut state = InvocationState::default();
    state.observe(observation("ready", &request, &failure));
    assert_eq!(
        state.host_error_preventing_result(None).as_deref(),
        Some("native.plugins.httpUncertain")
    );
    assert_eq!(
        state.observed_failure().as_deref(),
        Some("native.plugins.httpUncertain")
    );
}

#[test]
fn extension_status_text_never_enters_failure_details() {
    let request =
        json!({"operation":"protocol","protocol":"pop3","request":{"action":"extension"}});
    let result = Ok(json!({"status":"private server reply","lines":["mail data"]}));
    let receipt = observation("id", &request, &result);
    assert_eq!(receipt["result"], json!({"completed":true}));
    assert_eq!(
        ledger_receipt(&request, &result),
        json!({"success":true,"uncertain":false})
    );
}

#[test]
fn protocol_receipts_exclude_payloads_and_distinguish_rejected_from_uncertain_delivery() {
    let request = |protocol: &str, action: &str| json!({"operation":"protocol","protocol":protocol,"request":{"action":action,"input":"private-synthetic"}});
    let mut state = InvocationState::default();
    for (group, action) in [
        ("formats", "parseXml"),
        ("outbox", "parse"),
        ("imap", "fetchRaw"),
    ] {
        let read = request(group, action);
        let receipt = observation("read", &read, &Err("native.plugins.hostFailed".into()));
        assert_eq!(receipt["uncertain"], false);
        assert!(!receipt.to_string().contains("private-synthetic"));
        state.observations.push(receipt);
    }
    assert_eq!(state.host_error_preventing_result(None), None);
    let send = request("outbox", "finishSendStream");
    for (code, unknown) in [
        ("native.plugins.smtpFailed", false),
        ("native.plugins.smtpUncertain", true),
        (CANCELLED, true),
    ] {
        let error = Err(code.to_owned());
        let receipt = observation("send", &send, &error);
        assert_eq!(receipt["uncertain"], unknown);
        assert_eq!(ledger_receipt(&send, &error)["uncertain"], unknown);
        assert!(!receipt.to_string().contains("private-synthetic"));
        state.observations.push(receipt);
        assert!(state.host_error_preventing_result(None).is_some());
    }
}

#[test]
fn a_caught_host_read_error_does_not_override_a_production_result() {
    let state = InvocationState {
        observations: vec![
            observation(
                "lookup",
                &json!({"operation":"read"}),
                &Err("native.plugins.hostFailed".into()),
            ),
            observation(
                "draft",
                &json!({"operation":"dependenciesInvoke","pluginId":"situate-google"}),
                &Ok(json!({"id":"fixture-draft"})),
            ),
        ],
        ..Default::default()
    };
    assert_eq!(state.host_error_preventing_result(None), None);
}

#[test]
fn caught_fixture_host_denials_do_not_override_assertions_but_production_errors_do() {
    let mut state = InvocationState::default();
    assert_eq!(state.host_error_preventing_result(None), None);
    let receipt =
        json!({"operation":"http","error":"native.plugins.fixtureUnmatched","uncertain":true});
    state.observations.push(receipt.clone());
    assert_eq!(state.host_error_preventing_result(Some("fixture")), None);
    assert_eq!(
        state.host_error_preventing_result(None).as_deref(),
        Some(UNAVAILABLE)
    );
    assert_eq!(state.observations, vec![receipt]);
    assert_eq!(
        check_result(Ok(json!({"passed":true,"assertions":1}))).unwrap(),
        json!({"passed":true,"assertions":1})
    );
    let failed_assertion = check_result(Err(ToolOutcome::Completed(ToolResult::json(
        json!({"error":"plugins.checkAssertionFailed"}),
    ))))
    .unwrap();
    assert_eq!(failed_assertion["passed"], false);
    assert_eq!(failed_assertion["error"], "plugins.checkAssertionFailed");
}

#[path = "ai_executor_connection_tests.rs"]
mod connection_tests;

fn generation() -> Generation {
    Generation {
        connections: Default::default(),
        id: 1,
        plugin_id: "sample".into(),
        revision: Some("checked-revision".into()),
        incarnation: "captured-incarnation".into(),
        source: json!({}),
        revisions: HashMap::new(),
        incarnations: HashMap::new(),
        test_id: None,
        ready: Mutex::new(None),
        load_sent: AtomicBool::new(true),
        changed: Notify::new(),
        revoked: AtomicBool::new(false),
        ui_cancel: CancellationToken::new(),
        terminated: AtomicBool::new(false),
        invocations: Mutex::new(HashMap::new()),
    }
}

#[test]
fn view_generations_require_the_captured_dependency_versions_and_installations() {
    let mut origin = generation();
    let mut dependency = generation();
    dependency.plugin_id = "provider".into();
    origin
        .revisions
        .insert("provider".into(), dependency.revision.clone());
    origin
        .incarnations
        .insert("provider".into(), dependency.incarnation.clone());
    assert!(ready_generation(&dependency, &origin));
    dependency.test_id = Some("trial".into());
    assert!(!ready_generation(&dependency, &origin));
    dependency.test_id = None;
    dependency
        .revisions
        .insert("transitive".into(), Some("old".into()));
    assert!(!ready_generation(&dependency, &origin));
    dependency.revisions.clear();
    dependency.incarnation = "replacement".into();
    assert!(!ready_generation(&dependency, &origin));
    dependency.incarnation = "captured-incarnation".into();
    dependency.revoked.store(true, Ordering::Release);
    assert!(!ready_generation(&dependency, &origin));
}

#[test]
fn factory_failure_retains_its_sanitized_cause_before_generic_revocation() {
    let generation = generation();
    generation
        .fail_initialization(&json!("plugins.checkFailed"))
        .unwrap();
    generation.fail_initialization(&json!(UNAVAILABLE)).unwrap();
    assert!(
        matches!(&*generation.ready.lock().unwrap(),Some(Err(error)) if error=="plugins.checkFailed")
    );
    assert!(!generation.terminated.load(Ordering::Acquire));
}

#[test]
fn long_invocations_bound_replay_tracking_and_retain_uncertain_effects() {
    let mut state = InvocationState::default();
    let write = json!({"operation":"write"});
    state.observe(observation("1", &write, &Err(UNAVAILABLE.into())));
    state.admit("2", false).unwrap();
    state.admit("1", false).unwrap();
    state.pending -= 2;
    for id in 3..=4096 {
        let id = id.to_string();
        state.admit(&id, false).unwrap();
        state.observe(observation(
            &id,
            &json!({"operation":"read"}),
            &Ok(Value::Null),
        ));
        state.pending -= 1;
    }
    assert!(state.requests.len() <= 128);
    assert!(state.observations.len() <= 128);
    assert_eq!(state.observations.last().unwrap()["requestId"], "4096");
    assert_eq!(
        state.host_error_preventing_result(None).as_deref(),
        Some(UNAVAILABLE)
    );
    assert!(state.observations.iter().any(|r| r["uncertain"] == true));
    for id in ["1", "4096", "+4097", "04097", "0", "not-a-number"] {
        assert!(state.admit(id, false).is_err());
    }
    for id in 4097..4225 {
        state.admit(&id.to_string(), false).unwrap();
    }
    assert!(state.admit("4225", false).is_err());
    state.pending -= 1;
    state.admit("4225", false).unwrap();
}

#[test]
fn failed_staging_is_recoverable_but_interrupted_streaming_is_not() {
    for (protocol, action, error, expected) in [
        (
            "outbox",
            "writeSendStream",
            "native.plugins.mimeInvalid",
            false,
        ),
        (
            "outbox",
            "finishSendStream",
            "native.plugins.mimeInvalid",
            false,
        ),
        ("outbox", "finishSendStream", "ipc_invalid_arguments", false),
        (
            "outbox",
            "finishSendStream",
            "native.plugins.smtpUncertain",
            true,
        ),
        ("http", "writeStream", "native.plugins.networkFailed", false),
        (
            "http",
            "finishStream",
            "native.plugins.networkFailed",
            false,
        ),
        (
            "oauth",
            "revoke",
            "native.plugins.oauthRevokeUncertain",
            true,
        ),
        ("http", "abort", "native.plugins.httpUncertain", true),
        ("http", "abort", "native.plugins.hostCancelled", false),
    ] {
        let request =
            json!({"operation":"protocol","protocol":protocol,"request":{"action":action}});
        let mut state = InvocationState::default();
        let failure = Err(error.to_owned());
        assert_eq!(uncertain(&request, &failure), expected);
        state.observe(observation("1", &request, &failure));
        for n in 2..500 {
            state.observe(json!({"requestId":n,"operation":"protocolRead","error":"native.plugins.networkFailed","uncertain":false}));
        }
        assert_eq!(
            state.host_error_preventing_result(None).as_deref(),
            expected.then_some(error)
        );
    }
}

#[test]
fn duplicate_requests_and_terminal_callbacks_cannot_readmit_effects() {
    let mut state = InvocationState::default();
    state.admit("1", false).unwrap();
    assert!(state.admit("1", false).is_err());
    assert_eq!(state.pending, 1);
    state
        .complete(Terminal::Result(json!({"value":7})))
        .unwrap();
    assert!(
        state
            .complete(Terminal::Result(json!({"value":8})))
            .is_err()
    );
    assert!(state.admit("2", false).is_err());
    assert_eq!(state.pending, 1);
}

#[test]
fn revocation_denies_admission_without_discarding_observed_operations() {
    let mut state = InvocationState::default();
    state.admit("1", false).unwrap();
    state.complete(Terminal::Disconnected).unwrap();
    assert!(state.admit("2", false).is_err());
    state.observations.push(observation(
        "native-write",
        &json!({"operation":"write"}),
        &Ok(json!({"revision":"retained-write"})),
    ));
    state.pending -= 1;
    assert_eq!(state.pending, 0);
    assert_eq!(
        state.observations[0]["result"]["revision"],
        "retained-write"
    );
    assert!(matches!(state.terminal, Some(Terminal::Disconnected)));
}

#[test]
fn generation_loss_retains_observed_reply_but_interrupts_pending_effects() {
    let mut state = InvocationState::default();
    state.admit("1", false).unwrap();
    state
        .complete(Terminal::Result(
            json!({"content":[{"type":"text","text":"observed"}]}),
        ))
        .unwrap();
    state.disconnect();
    assert!(matches!(state.terminal, Some(Terminal::Disconnected)));
    assert_eq!(
        state.observations[0]["observedResult"]["content"][0]["text"],
        "observed"
    );
    assert_eq!(state.pending, 1);
    assert!(state.admit("2", false).is_err());
}

#[test]
fn a_settled_observed_result_is_not_reclassified_when_another_invocation_is_lost() {
    let mut state = InvocationState::default();
    state
        .complete(Terminal::Result(json!({"saved":true})))
        .unwrap();
    state.disconnect();
    assert!(matches!(state.terminal, Some(Terminal::Result(_))));
    assert!(state.observations.is_empty());
}

#[test]
fn cancellation_before_admission_does_not_consume_a_request_identity() {
    let mut state = InvocationState::default();
    assert!(state.admit("1", true).is_err());
    assert!(state.requests.is_empty());
    assert_eq!(state.pending, 0);
}

#[test]
fn retained_suboperation_observations_exclude_secrets_and_payloads() {
    let request = json!({"operation":"credentialGet","name":"synthetic"});
    let receipt = observation(
        "read-secret",
        &request,
        &Ok(json!({"value":"synthetic-secret"})),
    );
    assert_eq!(
        receipt,
        json!({"requestId":"read-secret","operation":"credentialGet","result":{"completed":true},"error":null,"uncertain":false})
    );
    let receipt = observation(
        "http",
        &json!({"operation":"http"}),
        &Ok(json!({"status":201,"body":"private body"})),
    );
    assert_eq!(receipt["result"], json!({"completed":true,"status":201}));
}

#[test]
fn failed_effect_is_not_reported_as_no_effect_or_success() {
    let receipt = observation(
        "effect",
        &json!({"operation":"http"}),
        &Err("native.plugins.httpFailed".into()),
    );
    assert_eq!(receipt["uncertain"], true);
    assert!(receipt["result"].is_null());
    assert_eq!(receipt["error"], "native.plugins.httpFailed");
}

#[test]
fn tool_descriptors_are_bounded_and_names_are_unique() {
    assert!(
        validate_definitions(&Definitions {
            tools: vec![json!({"name":"read","description":"Read","parameters":{"type":"object"}})],
            exports: vec!["fetch".into()],
            ..Definitions::default()
        })
        .is_ok()
    );
    assert!(
        validate_definitions(&Definitions {
            tools: vec![
                json!({"name":"read","description":"Read","parameters":{}}),
                json!({"name":"read","description":"Again","parameters":{}})
            ],
            ..Definitions::default()
        })
        .is_err()
    );
    assert!(
        validate_definitions(&Definitions {
            exports: vec!["fetch".into(), "fetch".into()],
            ..Definitions::default()
        })
        .is_err()
    );
}

#[test]
fn scheduling_is_optional_and_rejects_duplicate_ids() {
    let mut service: Definitions =
        serde_json::from_value(json!({"tools": [], "exports": ["refresh"]})).unwrap();
    assert!(service.schedules.is_empty());
    assert!(validate_definitions(&service).is_ok());
    let schedule = serde_json::from_value(json!({
        "id": "refresh", "title": "Refresh documents", "description": "Check the folder for updates.",
        "rule": {"kind": "interval", "start": 0, "seconds": 3600},
        "catchUp": "latest", "action": {"kind": "export", "name": "refresh"},
    })).unwrap();
    service.schedules.push(schedule);
    assert!(validate_definitions(&service).is_ok());
    service.schedules.push(service.schedules[0].clone());
    assert!(validate_definitions(&service).is_err());
}

pub(super) fn invocation() -> Invocation {
    Invocation {
        origin: InvocationOrigin::Background,
        connections: Default::default(),
        connection_lost: Arc::default(),
        id: uuid::Uuid::new_v4().to_string(),
        run_id: "manual-action".into(),
        cancel: CancellationToken::new(),
        original: None,
        progress: None,
        caller: None,
        interactive: false,
        check_owner: "demo".into(),
        protocols: protocols::Protocols::new(false),
        network: network::Network::default(),
        host: Default::default(),
        operation_gate: tokio::sync::Mutex::new(()),
        ledger: tokio::sync::Mutex::new(None),
        action: Mutex::new(None),
        images: Mutex::new(Vec::new()),
        require_view_icons: false,
        state: Mutex::new(InvocationState::default()),
        changed: Notify::new(),
    }
}

#[test]
fn retired_generation_before_admission_is_known_unavailable_not_disconnected() {
    let generation = generation();
    assert!(generation.revoke());
    assert!(generation.revoked.load(Ordering::Acquire));
    assert!(generation.invocations.lock().unwrap().is_empty());
    assert!(
        matches!(unavailable_before_dispatch(),ToolOutcome::Failed(error) if error==UNAVAILABLE)
    );
    assert!(matches!(
        disconnected(generation.id, vec![]),
        ToolOutcome::Disconnected { generation: 1, .. }
    ));
}

#[test]
fn revocation_between_early_check_and_registration_rejects_the_old_generation() {
    let generation = generation();
    let invocation = Arc::new(invocation());
    let dispatch = PendingDispatch::begin(invocation.clone()).unwrap();
    assert!(!generation.revoked.load(Ordering::Acquire));
    assert!(generation.revoke());
    assert!(!generation.register(invocation.clone()).unwrap());
    assert!(
        matches!(unavailable_before_dispatch(),ToolOutcome::Failed(error) if error==UNAVAILABLE)
    );
    assert!(generation.invocations.lock().unwrap().is_empty());
    assert!(invocation.action.lock().unwrap().is_none());
    assert!(invocation.ledger.try_lock().unwrap().is_none());
    assert!(invocation.state.lock().unwrap().requests.is_empty());
    drop(dispatch);
    assert_eq!(invocation.state.lock().unwrap().pending, 0);
}

#[test]
fn repeated_revocation_finishes_cancellation_when_the_first_revoker_is_between_flag_and_fence() {
    let generation = generation();
    let invocation = Arc::new(invocation());
    assert!(generation.register(invocation.clone()).unwrap());
    assert!(!generation.revoked.swap(true, Ordering::AcqRel));
    assert!(!generation.revoke());
    assert!(invocation.cancel.is_cancelled());
    assert!(matches!(
        invocation.state.lock().unwrap().terminal,
        Some(Terminal::Disconnected)
    ));
    assert!(!generation.terminated.load(Ordering::Acquire));
}

#[tokio::test]
async fn registered_invocation_waits_for_dispatch_and_owned_host_operation_after_revoke() {
    let generation = generation();
    let invocation = Arc::new(invocation());
    let dispatch = PendingDispatch::begin(invocation.clone()).unwrap();
    assert!(generation.register(invocation.clone()).unwrap());
    invocation.state.lock().unwrap().admit("1", false).unwrap();
    assert!(generation.revoke());
    let observed = generation
        .invocations
        .lock()
        .unwrap()
        .values()
        .cloned()
        .collect::<Vec<_>>();
    assert_eq!(observed.len(), 1);
    assert!(observed[0].cancel.is_cancelled());
    assert!(matches!(
        observed[0].state.lock().unwrap().terminal,
        Some(Terminal::Disconnected)
    ));
    let drained = wait_drained(&observed[0]);
    tokio::pin!(drained);
    assert!(futures_util::poll!(&mut drained).is_pending());
    drop(dispatch);
    assert!(futures_util::poll!(&mut drained).is_pending());
    invocation.state.lock().unwrap().pending -= 1;
    invocation.changed.notify_waiters();
    drained.await.unwrap();
}

#[tokio::test]
async fn ledger_intent_remains_owned_when_its_caller_future_is_dropped() {
    for succeeds in [true, false] {
        let directory = tempfile::tempdir().unwrap();
        let store = Arc::new(Store::new(directory.path().join("actions")));
        let writer = store.clone();
        let generation = generation();
        let invocation = Arc::new(invocation());
        let id = invocation.id.clone();
        let dispatch = PendingDispatch::begin(invocation.clone()).unwrap();
        assert!(generation.register(invocation.clone()).unwrap());
        let (started, entered) = oneshot::channel();
        let (release, waiting) = std::sync::mpsc::channel();
        let intent = persist_manual_intent(invocation.clone(), store, move || {
            started.send(()).unwrap();
            waiting.recv().unwrap();
            if succeeds {
                writer
                    .create(&id, &fingerprint(b"workspace-session"), "sample", 1, "hold")
                    .map_err(persistence_error)
            } else {
                Err("native.plugins.stateSaveFailed".into())
            }
        });
        let mut intent = Box::pin(intent);
        assert!(futures_util::poll!(intent.as_mut()).is_pending());
        entered.await.unwrap();
        generation.revoke();
        drop(intent);
        drop(dispatch);
        let drained = wait_drained(&invocation);
        tokio::pin!(drained);
        assert!(futures_util::poll!(&mut drained).is_pending());
        assert!(invocation.ledger.lock().await.is_none());
        release.send(()).unwrap();
        drained.await.unwrap();
        assert_eq!(invocation.ledger.lock().await.is_some(), succeeds);
        finalize_manual(&invocation).await.unwrap();
        if succeeds {
            assert_eq!(
                invocation
                    .ledger
                    .lock()
                    .await
                    .as_ref()
                    .unwrap()
                    .record
                    .status(),
                ActionStatus::Disconnected
            );
        }
    }
}

fn manual_invocation() -> (tempfile::TempDir, Invocation) {
    let directory = tempfile::tempdir().unwrap();
    let store = Arc::new(Store::new(directory.path().join("actions")));
    let id = uuid::Uuid::new_v4().to_string();
    let record = store
        .create(&id, &fingerprint(b"workspace-session"), "demo", 7, "send")
        .unwrap();
    let invocation = Invocation {
        origin: InvocationOrigin::Background,
        connections: Default::default(),
        connection_lost: Arc::default(),
        id,
        run_id: "manual-action".into(),
        cancel: CancellationToken::new(),
        original: None,
        progress: None,
        caller: None,
        interactive: false,
        check_owner: "demo".into(),
        protocols: protocols::Protocols::new(false),
        network: network::Network::default(),
        host: Default::default(),
        operation_gate: tokio::sync::Mutex::new(()),
        ledger: tokio::sync::Mutex::new(Some(ManualLedger {
            store,
            record,
            staged: None,
            error: None,
        })),
        action: Mutex::new(None),
        images: Mutex::new(Vec::new()),
        require_view_icons: false,
        state: Mutex::new(InvocationState::default()),
        changed: Notify::new(),
    };
    (directory, invocation)
}
#[test]
fn local_reads_share_the_next_receipt_but_failures_and_effects_are_durable_before_reply() {
    tauri::async_runtime::block_on(async {
        let (_directory, invocation) = manual_invocation();
        let store = invocation
            .ledger
            .lock()
            .await
            .as_ref()
            .unwrap()
            .store
            .clone();
        let read = json!({"operation":"read","area":"files"});
        let success = json!({"success":true,"uncertain":false});
        for _ in 0..8 {
            observe_manual(&invocation, &read, success.clone())
                .await
                .unwrap();
        }
        assert_eq!(store.load(&invocation.id).unwrap().revision(), 0);
        observe_manual(&invocation, &json!({"operation":"edit"}), success.clone())
            .await
            .unwrap();
        let saved = store.load(&invocation.id).unwrap();
        assert_eq!(saved.revision(), 1);
        assert_eq!(saved.observations().len(), 9);
        observe_manual(
            &invocation,
            &read,
            json!({"success":false,"uncertain":false}),
        )
        .await
        .unwrap();
        assert_eq!(store.load(&invocation.id).unwrap().revision(), 2);
        observe_manual(&invocation, &read, success).await.unwrap();
        invocation.state.lock().unwrap().terminal =
            Some(Terminal::Result(json!({"isError":false})));
        finalize_manual(&invocation).await.unwrap();
        let completed = store.load(&invocation.id).unwrap();
        assert_eq!(completed.status(), ActionStatus::Completed);
        assert_eq!(completed.revision(), 3);
        assert_eq!(completed.observations().len(), 11);
    });
}

#[test]
fn concurrent_manual_finalizers_commit_one_terminal_revision() {
    tauri::async_runtime::block_on(async {
        for (terminal, expected) in [
            (
                Terminal::Result(json!({"isError":false})),
                ActionStatus::Completed,
            ),
            (Terminal::Disconnected, ActionStatus::Disconnected),
        ] {
            let (_directory, invocation) = manual_invocation();
            {
                let mut state = invocation.state.lock().unwrap();
                state.observations.push(observation(
                    "lookup",
                    &json!({"operation":"read"}),
                    &Err("native.plugins.hostFailed".into()),
                ));
                state.terminal = Some(terminal);
            }
            let ledger = invocation.ledger.lock().await;
            let revision = ledger.as_ref().unwrap().record.revision();
            let mut execute = Box::pin(finalize_manual(&invocation));
            let mut stop = Box::pin(finalize_manual(&invocation));
            let mut abort = Box::pin(finalize_manual(&invocation));
            assert!(futures_util::poll!(execute.as_mut()).is_pending());
            assert!(futures_util::poll!(stop.as_mut()).is_pending());
            assert!(futures_util::poll!(abort.as_mut()).is_pending());
            drop(ledger);
            let results = tokio::join!(execute, stop, abort);
            assert_eq!(results, (Ok(()), Ok(()), Ok(())));
            let record = {
                let ledger = invocation.ledger.lock().await;
                let ledger = ledger.as_ref().unwrap();
                assert!(ledger.staged.is_none());
                assert!(ledger.error.is_none());
                ledger.store.load(&invocation.id).unwrap()
            };
            assert_eq!(record.status(), expected);
            assert_eq!(record.revision(), revision + 1);
            finalize_manual(&invocation).await.unwrap();
            assert!(
                save_manual(&invocation, |record| record
                    .observe(&uuid::Uuid::new_v4().to_string(), json!({"success":true})))
                .await
                .is_err()
            );
            let ledger = invocation.ledger.lock().await;
            assert_eq!(
                ledger.as_ref().unwrap().store.load(&invocation.id).unwrap(),
                record
            );
        }
    });
}

#[test]
fn concurrent_finalization_preserves_failed_terminal_persistence_for_retry() {
    tauri::async_runtime::block_on(async {
        let (directory, invocation) = manual_invocation();
        invocation.state.lock().unwrap().terminal = Some(Terminal::Disconnected);
        std::fs::rename(
            directory.path().join("actions"),
            directory.path().join("retained"),
        )
        .unwrap();
        std::fs::write(directory.path().join("actions"), b"not a directory").unwrap();
        let ledger = invocation.ledger.lock().await;
        let original = ledger.as_ref().unwrap().record.clone();
        let mut execute = Box::pin(finalize_manual(&invocation));
        let mut stop = Box::pin(finalize_manual(&invocation));
        let mut abort = Box::pin(finalize_manual(&invocation));
        assert!(futures_util::poll!(execute.as_mut()).is_pending());
        assert!(futures_util::poll!(stop.as_mut()).is_pending());
        assert!(futures_util::poll!(abort.as_mut()).is_pending());
        drop(ledger);
        let results = tokio::join!(execute, stop, abort);
        let error = Err("native.plugins.stateSaveFailed".to_owned());
        assert_eq!(results, (error.clone(), error.clone(), error));
        assert_eq!(
            Store::new(directory.path().join("retained"))
                .load(&invocation.id)
                .unwrap(),
            original
        );
        {
            let mut ledger = invocation.ledger.lock().await;
            let ledger = ledger.as_mut().unwrap();
            assert_eq!(
                ledger.error.as_deref(),
                Some("native.plugins.stateSaveFailed")
            );
            assert_eq!(ledger.record, original);
            let staged = ledger.staged.clone().unwrap();
            assert_eq!(staged.status(), ActionStatus::Disconnected);
            assert!(staged.uncertain());
            assert_eq!(staged.revision(), original.revision() + 1);
            std::fs::remove_file(directory.path().join("actions")).unwrap();
            std::fs::rename(
                directory.path().join("retained"),
                directory.path().join("actions"),
            )
            .unwrap();
            persist_manual_staged(ledger).await.unwrap();
            assert!(ledger.staged.is_none());
            assert!(ledger.error.is_none());
            assert_eq!(ledger.record, staged);
            assert_eq!(ledger.store.load(&invocation.id).unwrap(), staged);
        }
        finalize_manual(&invocation).await.unwrap();
        let ledger = invocation.ledger.lock().await;
        assert_eq!(
            ledger.as_ref().unwrap().record.revision(),
            original.revision() + 1
        );
    });
}

#[test]
fn failed_observation_persistence_retains_intent_and_blocks_later_receipts() {
    tauri::async_runtime::block_on(async {
        let (directory, invocation) = manual_invocation();
        std::fs::rename(
            directory.path().join("actions"),
            directory.path().join("retained"),
        )
        .unwrap();
        std::fs::write(directory.path().join("actions"), b"not a directory").unwrap();
        let request = uuid::Uuid::new_v4().to_string();
        assert!(
            save_manual(&invocation, |record| record
                .observe(&request, json!({"success":true,"statusCode":201})))
            .await
            .is_err()
        );
        assert!(
            save_manual(&invocation, |record| record
                .observe(&uuid::Uuid::new_v4().to_string(), json!({"success":true})))
            .await
            .is_err()
        );
        let ledger = invocation.ledger.lock().await;
        let ledger = ledger.as_ref().unwrap();
        assert!(ledger.staged.is_some());
        assert!(ledger.record.observations().is_empty());
        assert!(
            Store::new(directory.path().join("retained"))
                .load(&invocation.id)
                .unwrap()
                .observations()
                .is_empty()
        );
    });
}

#[test]
fn interrupted_manual_receipt_records_known_outcomes_without_replaying() {
    tauri::async_runtime::block_on(async {
        let (_directory, invocation) = manual_invocation();
        let native_request = uuid::Uuid::new_v4().to_string();
        save_manual(&invocation, |record| {
            record.observe(
                &native_request,
                json!({"success":true,"revision":"saved-revision"}),
            )
        })
        .await
        .unwrap();
        invocation.state.lock().unwrap().terminal = Some(Terminal::Disconnected);
        finalize_manual(&invocation).await.unwrap();
        let ledger = invocation.ledger.lock().await;
        let ledger = ledger.as_ref().unwrap();
        let observed = ledger.store.load(&invocation.id).unwrap();
        assert_eq!(observed.status(), ActionStatus::Disconnected);
        assert!(observed.uncertain());
        assert_eq!(
            observed.observations()[0].receipt["revision"],
            "saved-revision"
        );
        assert_eq!(ledger.store.load(&invocation.id).unwrap(), observed);
    });
}

#[test]
fn manual_receipts_discard_credentials_and_payloads() {
    assert_eq!(
        ledger_receipt(
            &json!({"operation":"credentialGet"}),
            &Ok(json!({"value":"secret"}))
        ),
        json!({"success":true,"uncertain":false})
    );
}

#[test]
fn plugin_tool_content_and_details_are_not_wrapped_or_reclassified() {
    let content = json!([{"type":"text","text":"Saved"},{"type":"image","data":"c3ludGhldGlj","mimeType":"image/png"}]);
    let details = json!({"revision":"native-revision"});
    let result =
        plugin_tool_result(json!({"content":content,"details":details,"structuredContent":{"saved":true},"isError":true})).unwrap();
    assert_eq!(result.content, content.as_array().unwrap().clone());
    assert_eq!(result.details, details);
    assert_eq!(result.structured_content, Some(json!({"saved":true})));
    assert!(result.is_error);
    assert!(plugin_tool_result(json!({"text":"not a tool result"})).is_err());
    assert!(plugin_tool_result(json!({"content":[{"type":"text","text":7}]})).is_err());
    assert!(plugin_tool_result(json!({"content":[],"isError":"false"})).is_err());
}

#[test]
fn worker_exception_text_cannot_leak_private_values_into_results() {
    assert_eq!(
        worker_error(&json!("synthetic-private-credential")),
        UNAVAILABLE
    );
    assert_eq!(
        worker_error(&json!("native.synthetic_private_credential")),
        UNAVAILABLE
    );
    assert_eq!(
        worker_error(&json!("plugins.checkAssertionFailed")),
        "plugins.checkAssertionFailed"
    );
    assert_eq!(
        worker_error(&json!("native.plugins.stateConflict")),
        "native.plugins.stateConflict"
    );
}

#[test]
fn native_tool_capture_respects_platforms_and_complete_acyclic_dependencies() {
    use situate_core::plugins::runtime::{Listing, Summary};
    let mut entries = Vec::new();
    for (id, dependencies, enabled) in [
        ("base", vec![], true),
        ("consumer", vec!["base"], true),
        ("cycle-a", vec!["cycle-b"], true),
        ("cycle-b", vec!["cycle-a"], true),
        ("cyclic-consumer", vec!["cycle-a"], true),
        ("missing-consumer", vec!["missing"], true),
        ("disabled", vec![], false),
        ("disabled-consumer", vec!["disabled"], true),
    ] {
        let manifest=serde_json::from_value(json!({"schemaVersion":3,"id":id,"name":id,"description":"Fixture","serviceEntry":"service.js","dependencies":dependencies})).unwrap();
        entries.push(Summary {
            id: id.into(),
            enabled,
            manifest: Some(manifest),
            error: None,
            revision: None,
            incarnation: None,
            required_app_version: None,
            activation_pending: false,
            device_setup_required: false,
        });
    }
    let excluded = if cfg!(target_os = "ios") {
        "macos"
    } else {
        "ios"
    };
    entries.push(Summary{id:"other-platform".into(),enabled:true,manifest:Some(serde_json::from_value(json!({"schemaVersion":3,"id":"other-platform","name":"Other","description":"Fixture","serviceEntry":"service.js","platforms":[excluded]})).unwrap()),error:None,revision:None,incarnation:None,required_app_version:None,activation_pending:false,device_setup_required:false});
    let manifest=serde_json::from_value(json!({"schemaVersion":3,"id":"platform-consumer","name":"Consumer","description":"Fixture","serviceEntry":"service.js","dependencies":["other-platform"]})).unwrap();
    entries.push(Summary {
        id: "platform-consumer".into(),
        enabled: true,
        manifest: Some(manifest),
        error: None,
        revision: None,
        incarnation: None,
        required_app_version: None,
        activation_pending: false,
        device_setup_required: false,
    });
    assert_eq!(
        supported_plugins(
            &Listing {
                plugins: entries,
                revision: None
            },
            |_| false
        ),
        HashSet::from(["base".into(), "consumer".into()])
    );
}

#[test]
fn closing_a_scope_without_an_executor_does_not_block_its_replacement() {
    let app = tauri::test::mock_app();
    app.manage(Executors::default());
    let state = app.state::<Executors>();
    state.closing.lock().unwrap().insert("scope".into());
    state
        .gates
        .lock()
        .unwrap()
        .insert("scope".into(), Arc::new(tokio::sync::Mutex::new(())));
    state
        .dispatched
        .lock()
        .unwrap()
        .insert(("scope".into(), "run".into(), "tool".into()));
    invalidate_scope(app.handle(), "scope");
    assert!(!state.closing.lock().unwrap().contains("scope"));
    assert!(!state.gates.lock().unwrap().contains_key("scope"));
    assert!(state.dispatched.lock().unwrap().is_empty());
    assert!(!has_any_active(app.handle()).unwrap());
}

#[test]
fn unavailable_definitions_are_bound_to_the_captured_source_and_explicit_recovery() {
    let app = tauri::test::mock_app();
    app.manage(Executors::default());
    let source = json!({"manifest":{"id":"sample","name":"Sample"},"serviceEntry":"export default()=>({})","skills":[]});
    let revisions = HashMap::from([("sample".into(), Some("revision-a".into()))]);
    let incarnations = HashMap::from([("sample".into(), "incarnation-a".into())]);
    let signature = source_fingerprint(&source, &revisions, &incarnations);
    let warning =
        json!({"pluginId":"sample","reason":"initializationUnavailable","error":UNAVAILABLE});
    remember_unavailable(
        app.handle(),
        "scope",
        "sample".into(),
        signature.clone(),
        warning.clone(),
        HashSet::from(["sample".into()]),
    )
    .unwrap();
    assert_eq!(
        cached_unavailable(app.handle(), "scope", "sample", &signature).unwrap(),
        Some(warning.clone())
    );
    assert!(
        cached_unavailable(app.handle(), "other-scope", "sample", &signature)
            .unwrap()
            .is_none()
    );
    let mut changed_revisions = revisions.clone();
    changed_revisions.insert("dependency".into(), Some("new-dependency-revision".into()));
    assert!(
        cached_unavailable(
            app.handle(),
            "scope",
            "sample",
            &source_fingerprint(&source, &changed_revisions, &incarnations)
        )
        .unwrap()
        .is_none()
    );
    let mut changed_incarnations = incarnations.clone();
    changed_incarnations.insert("sample".into(), "replacement-incarnation".into());
    assert!(
        cached_unavailable(
            app.handle(),
            "scope",
            "sample",
            &source_fingerprint(&source, &revisions, &changed_incarnations)
        )
        .unwrap()
        .is_none()
    );
    let mut changed = source.clone();
    changed["serviceEntry"] = json!("export default()=>({exports:{read(){}}})");
    assert!(
        cached_unavailable(
            app.handle(),
            "scope",
            "sample",
            &source_fingerprint(&changed, &revisions, &incarnations)
        )
        .unwrap()
        .is_none()
    );
    remember_unavailable(
        app.handle(),
        "scope",
        "consumer".into(),
        "consumer-signature".into(),
        warning.clone(),
        HashSet::from(["sample".into(), "consumer".into()]),
    )
    .unwrap();
    remember_unavailable(
        app.handle(),
        "scope",
        "unrelated".into(),
        "other-signature".into(),
        warning,
        HashSet::from(["unrelated".into()]),
    )
    .unwrap();
    clear_unavailable(app.handle(), "scope", Some("sample"));
    assert!(
        cached_unavailable(app.handle(), "scope", "sample", &signature)
            .unwrap()
            .is_none()
    );
    assert!(
        cached_unavailable(app.handle(), "scope", "consumer", "consumer-signature")
            .unwrap()
            .is_none()
    );
    assert!(
        cached_unavailable(app.handle(), "scope", "unrelated", "other-signature")
            .unwrap()
            .is_some()
    );
}

#[test]
fn skill_catalog_and_load_use_the_same_captured_package() {
    let text = "---\nname: review\ndescription: >-\n  Review workspace\n  sources.\n---\nCaptured guidance";
    let mut source = json!({"manifest":{"id":"knowledge","name":"Knowledge","description":"Manage sources"},"skills":[{"path":"SKILL.md","text":text},{"path":"legacy.md","text":"Legacy guidance"}]});
    let captured = CapturedTools {
        skills: source_skills(&source, &Some("checked-revision".into()), "instance"),
        ..Default::default()
    };
    source["skills"][0]["text"] = json!("Later mutable content");
    assert_eq!(
        captured.skill_catalog(),
        vec![
            json!({"id":"knowledge/SKILL.md","pluginId":"knowledge","pluginName":"Knowledge","name":"review","description":"Review workspace sources."}),
            json!({"id":"knowledge/legacy.md","pluginId":"knowledge","pluginName":"Knowledge","name":"legacy.md","description":"Manage sources"}),
        ]
    );
    assert_eq!(captured.definitions().len(), 1);
    assert_eq!(captured.definitions()[0]["name"], "load_plugin_skill");
    assert!(CapturedTools::default().definitions().is_empty());
    assert!(
        captured
            .load_skill("run-a", &json!({"id":"disabled/SKILL.md"}))
            .is_err()
    );
    assert!(
        captured
            .load_skill(
                "run-a",
                &json!({"id":"knowledge/SKILL.md","path":"other.md"})
            )
            .is_err()
    );

    let result = captured
        .load_skill("run-a", &json!({"id":"knowledge/SKILL.md"}))
        .unwrap();
    assert_eq!(result.details["skillName"], "review");
    assert_eq!(result.details["pluginName"], "Knowledge");
    let receipt = json!({"role":"toolResult","toolName":"load_plugin_skill","isError":false,"content":result.content,"details":result.details});
    assert!(!receipt.to_string().contains("Captured guidance"));

    let mut current = receipt.clone();
    captured.resolve_skill_result("run-a", &mut current);
    let loaded: Value =
        serde_json::from_str(current["content"][0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(loaded["text"], text);
    assert_eq!(loaded["revision"], "checked-revision");
    assert_eq!(loaded["incarnation"], "instance");

    let mut legacy = receipt.clone();
    let details = legacy["details"].as_object_mut().unwrap();
    details.remove("skillName");
    details.remove("pluginName");
    captured.resolve_skill_result("run-a", &mut legacy);
    assert_eq!(legacy["content"], current["content"]);

    let mut later = receipt.clone();
    captured.resolve_skill_result("run-b", &mut later);
    assert!(!later.to_string().contains("Captured guidance"));

    let recaptured = CapturedTools {
        skills: source_skills(&source, &Some("checked-revision".into()), "instance"),
        ..Default::default()
    };
    let mut changed = receipt;
    recaptured.resolve_skill_result("run-a", &mut changed);
    assert!(!changed.to_string().contains("Later mutable content"));
    assert!(
        changed["content"][0]["text"]
            .as_str()
            .unwrap()
            .contains("Use the current catalog")
    );
}

#[cfg(target_os = "macos")]
#[test]
fn executor_controls_remain_authorized_while_lifecycle_admission_is_held() {
    let location = situate_core::workspaces::Location {
        id: "synthetic".into(),
        name: "Synthetic".into(),
        display: "Synthetic".into(),
        kind: "path".into(),
        handle: "synthetic".into(),
    };
    for update in [true, false] {
        let app = tauri::test::mock_builder()
            .manage(crate::workspaces::test_workspaces(&[(
                "workspace-1",
                location.clone(),
            )]))
            .manage(crate::lifecycle::Quit::default())
            .manage(Executors::default())
            .build(tauri::test::mock_context(tauri::test::noop_assets()))
            .unwrap();
        let retained = Request::Activity
            .authorization(app.handle(), "workspace-1", "synthetic")
            .unwrap();
        if update {
            crate::updates::hold_test_admission(app.handle());
            assert!(crate::updates::admission_held(app.handle()));
        } else {
            *app.state::<crate::lifecycle::Quit>()
                .pending
                .lock()
                .unwrap() = Some(crate::lifecycle::QuitAttempt {
                token: "quit-test".into(),
                participants: HashMap::new(),
                ready: HashSet::new(),
            });
            assert!(crate::lifecycle::ordinary_quit_pending(app.handle()));
        }
        assert!(crate::lifecycle::quit_pending(app.handle()));
        assert!(matches!(
            crate::workspaces::authorization_session(app.handle(), "workspace-1", "synthetic"),
            Err(error) if error == "native.workspace.quitting"
        ));
        for request in [Request::Activity, Request::Stop] {
            let cold = request
                .authorization(app.handle(), "workspace-1", "synthetic")
                .unwrap();
            for authorization in [&cold, &retained] {
                crate::workspaces::with_retained_control(
                    app.handle(),
                    "workspace-1",
                    authorization,
                    || Ok(()),
                )
                .unwrap();
                assert!(
                    crate::workspaces::with_retained_control(
                        app.handle(),
                        "workspace-2",
                        authorization,
                        || Ok(())
                    )
                    .is_err()
                );
            }
            for (window, scope) in [("workspace-2", "synthetic"), ("workspace-1", "missing")] {
                assert!(request.authorization(app.handle(), window, scope).is_err());
            }
        }
        for request in [
            Request::Snapshot,
            Request::Invoke {
                plugin_id: "sample".into(),
                export_name: "run".into(),
                args: Value::Null,
                generation: 1,
                dependency: None,
                user_activated: false,
                read_id: None,
            },
            Request::PendingPersistences,
        ] {
            assert!(
                matches!(request.authorization(app.handle(), "workspace-1", "synthetic"), Err(error) if error == "native.workspace.quitting")
            );
        }
        assert!(
            app.state::<Executors>()
                .workspaces
                .lock()
                .unwrap()
                .is_empty()
        );
        assert!(app.state::<Executors>().gates.lock().unwrap().is_empty());
        let reopened = tauri::test::mock_builder()
            .manage(crate::workspaces::test_workspaces(&[(
                "workspace-1",
                location.clone(),
            )]))
            .build(tauri::test::mock_context(tauri::test::noop_assets()))
            .unwrap();
        assert!(
            crate::workspaces::with_retained_control(
                reopened.handle(),
                "workspace-1",
                &retained,
                || Ok(())
            )
            .is_err()
        );
    }
}

#[tokio::test]
async fn pending_socket_reads_allow_writes_but_writes_remain_serialized() {
    let owner = invocation();
    for (read, write) in [
        (
            json!({"operation":"socketRead"}),
            json!({"operation":"socketWrite"}),
        ),
        (
            json!({"operation":"protocol","protocol":"websocket","request":{"action":"receive"}}),
            json!({"operation":"protocol","protocol":"websocket","request":{"action":"send"}}),
        ),
    ] {
        let _read = owner.operation_permit(&read).await;
        let mut first = Box::pin(owner.operation_permit(&write));
        let std::task::Poll::Ready(permit) = futures_util::poll!(&mut first) else {
            panic!("write blocked behind receive");
        };
        let mut second = Box::pin(owner.operation_permit(&write));
        assert!(futures_util::poll!(&mut second).is_pending());
        drop(permit);
        assert!(futures_util::poll!(&mut second).is_ready());
    }
}

#[tokio::test]
async fn plugin_host_socket_close_interrupts_a_read_and_revocation_drops_idle_sockets() {
    use tokio::io::AsyncReadExt;
    let generation = generation();
    let owner = Arc::new(invocation());
    assert!(generation.register(owner.clone()).unwrap());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let connect = json!({"operation":"socketConnect","host":"127.0.0.1","port":listener.local_addr().unwrap().port(),"tls":false});
    let open = || {
        owner.network.execute(
            serde_json::from_value(connect.clone()).unwrap(),
            None,
            &owner.cancel,
        )
    };
    let id = open().await.unwrap()["socketId"].clone();
    let (_peer, _) = listener.accept().await.unwrap();
    let read = json!({"operation":"socketRead","socketId":id,"maxBytes":1});
    owner.admit_host("1", &read).unwrap();
    let gate = owner.operation_permit(&read).await;
    let mut pending = Box::pin(owner.network.execute(
        serde_json::from_value(read).unwrap(),
        None,
        &owner.cancel,
    ));
    assert!(futures_util::poll!(&mut pending).is_pending());
    let close = json!({"operation":"socketClose","socketId":id});
    assert!(owner.admit_host("1", &close).is_err());
    assert!(futures_util::poll!(&mut pending).is_pending());
    owner.admit_host("2", &close).unwrap();
    assert!(matches!(
        futures_util::poll!(&mut pending),
        std::task::Poll::Ready(Err(_))
    ));
    drop(gate);
    owner
        .network
        .execute(serde_json::from_value(close).unwrap(), None, &owner.cancel)
        .await
        .unwrap();
    open().await.unwrap();
    let (mut idle, _) = listener.accept().await.unwrap();
    generation.revoke();
    assert_eq!(
        tokio::time::timeout(std::time::Duration::from_secs(1), idle.read(&mut [0]))
            .await
            .unwrap()
            .unwrap(),
        0
    );
}

#[test]
fn host_ipc_rejects_obsolete_execution_approval_fields() {
    let request = json!({"operation":"http","url":"https://example.invalid/","method":"POST","headers":{},"body":null,"approved":true});
    assert!(serde_json::from_value::<crate::plugin_host::Request>(request).is_err());
    let request:crate::plugin_host::Request=serde_json::from_value(json!({"operation":"http","url":"https://example.invalid/","method":"post","headers":{},"body":null})).unwrap();
    assert!(matches!(request, crate::plugin_host::Request::Http { .. }));
    assert!(serde_json::from_value::<Request>(json!({"operation":"pendingApprovals"})).is_err());
    assert!(
        serde_json::from_value::<Request>(json!({"operation":"decide","id":"old","allowed":true}))
            .is_err()
    );
}
