use super::*;
fn config() -> crate::RunConfig {
    crate::RunConfig {
        settings: Value::Null,
        instructions: vec![],
        context_window: 1024,
        max_tokens: 256,
        generate_title: false,
        generate_comments: false,
    }
}
fn user(text: &str) -> Value {
    json!({"role":"user","content":text,"timestamp":1})
}
fn call(ids: &[&str]) -> Value {
    json!({"role":"assistant","content":ids.iter().map(|id|json!({"type":"toolCall","id":id,"name":"read","arguments":{}})).collect::<Vec<_>>(),"timestamp":2,"stopReason":"toolUse","usage":null})
}
fn result(id: &str, name: &str, text: &str, error: bool) -> Value {
    json!({"role":"toolResult","toolCallId":id,"toolName":name,"content":[{"type":"text","text":text}],"isError":error,"timestamp":3,"details":{"receipt":"unchanged"}})
}

#[test]
fn summary_chunks_exclude_opaque_continuation_without_mutating_canonical_records() {
    let source = vec![
        json!({"role":"assistant","timestamp":1,"stopReason":"toolUse","usage":null,
        "continuation":{"format":"anthropic-messages","data":{"signature":"OpaqueSentinel-root"}},
        "textSignature":"OpaqueSentinel-root-text","thinkingSignature":"OpaqueSentinel-root-thinking","thoughtSignature":"OpaqueSentinel-root-call",
        "content":[
            {"type":"text","text":"Visible answer","textSignature":"OpaqueSentinel-text","continuation":{"data":"OpaqueSentinel-text-continuation"}},
            {"type":"thinking","thinking":"Visible reasoning","thinkingSignature":"OpaqueSentinel-thinking"},
            {"type":"thinking","thinking":"OpaqueSentinel-redacted","redacted":true,"thinkingSignature":"OpaqueSentinel-redacted-signature","continuation":{"data":"OpaqueSentinel-redacted-continuation"}},
            {"type":"toolCall","id":"call","name":"read","arguments":{"path":"note.md"},"thoughtSignature":"OpaqueSentinel-call","continuation":{"data":"OpaqueSentinel-call-continuation"}}
        ]}),
    ];
    let original = source.clone();
    let summary = summary_source(&source, false);
    assert!(!summary.contains("OpaqueSentinel"));
    let projected: Value = serde_json::from_str(&summary).unwrap();
    assert_eq!(projected[0]["content"][0]["text"], "Visible answer");
    assert_eq!(projected[0]["content"][1]["thinking"], "Visible reasoning");
    assert_eq!(
        projected[0]["content"][2],
        json!({"type":"thinking","thinking":"","redacted":true})
    );
    assert_eq!(
        projected[0]["content"][3]["arguments"],
        json!({"path":"note.md"})
    );
    assert_eq!(source, original);
}

#[test]
fn summary_budget_uses_own_instructions_and_reserves_bounded_output_and_previous_summary() {
    let mut main = config();
    main.context_window = 32768;
    main.max_tokens = 16384;
    main.instructions =
        vec![json!({"role":"system","content":"PrivateMainInstructions".repeat(1000)})];
    main.generate_title = true;
    main.generate_comments = true;
    let summary = summary_config(&main);
    assert_eq!(summary.max_tokens, 4096);
    assert_eq!(summary.context_window, main.context_window);
    assert!(!summary.generate_title && !summary.generate_comments);
    assert!(
        !serde_json::to_string(&summary.instructions)
            .unwrap()
            .contains("PrivateMainInstructions")
    );
    let mut small_output = main.clone();
    small_output.max_tokens = 256;
    assert_eq!(summary_config(&small_output).max_tokens, 256);
    let source = "x".repeat(100000);
    let previous = "s".repeat(18000);
    for order in [SummaryOrder::Append, SummaryOrder::Prepend] {
        let mut remaining = source.as_str();
        let first = order.next_prompt(&mut remaining, "", &summary).unwrap();
        let consumed = source.len() - remaining.len();
        let mut remaining = source.as_str();
        let next = order
            .next_prompt(&mut remaining, &previous, &summary)
            .unwrap();
        assert!(source.len() - remaining.len() < consumed);
        assert!(next.contains(&previous));
        for prompt in [first, next] {
            let used =
                summary.instructions.iter().map(tokens).sum::<u64>() + tokens(&user(&prompt));
            assert!(used + summary.max_tokens <= summary.context_window);
        }
        let mut remaining = source.as_str();
        assert_eq!(
            order.next_prompt(&mut remaining, &source, &summary),
            Err("chat.compactionFailed".into())
        );
        assert_eq!(remaining, source);
    }
}

#[test]
fn one_summary_keeps_decisions_and_effects_by_omitting_reference_docs() {
    let mut cfg = config();
    cfg.context_window = 32768;
    cfg.max_tokens = 4096;
    cfg.instructions = vec![json!({"role":"system","content":"main".repeat(5000)})];
    let mut source = vec![user("Keep inbox.md; do not send mail.")];
    for i in 0..6 {
        let id = format!("read-{i}");
        let mut read = call(&[&id]);
        read["content"][0]["name"] = json!("read_plugin_development");
        read["content"][0]["arguments"] = json!({"resource":format!("chapter-{i}")});
        source.push(read);
        source.push(result(
            &id,
            "read_plugin_development",
            &"Replaceable.".repeat(1000),
            false,
        ));
    }
    for (name, text, failed) in [
        (
            "read",
            format!("Only observation: {}", "data".repeat(11000)),
            false,
        ),
        ("write", "Saved revision abc".into(), false),
        ("read", "Access denied".into(), true),
        ("send", "Disconnected: delivery unknown".into(), true),
    ] {
        let mut request = call(&[name]);
        request["content"][0]["name"] = json!(name);
        source.push(request);
        source.push(result(name, name, &text, failed));
    }
    source.push(user(&"Current request ".repeat(600)));
    let original = source.clone();
    let (main, boundary, _) = plan(&source, None, &cfg, &[]);
    let (prefix, recent) = source.split_at(boundary.unwrap());
    assert_eq!(&main[prefix.len()..], recent);
    let input = SummaryOrder::Append
        .prepare(prefix, "Prior decision", &summary_config(&cfg))
        .unwrap();
    let mut remaining = input.as_str();
    let prompt = SummaryOrder::Append
        .next_prompt(&mut remaining, "Prior decision", &summary_config(&cfg))
        .unwrap();
    assert!(remaining.is_empty(), "{} bytes left", remaining.len());
    assert!(prompt.contains("Prior decision"));
    assert!(prompt.contains(&input));
    assert!(!input.contains("Replaceable."));
    assert!(!input.contains("Current request"));
    for fact in [
        "Keep inbox.md; do not send mail.",
        "chapter-5",
        "Only observation:",
    ] {
        assert!(input.contains(fact), "{fact}");
    }
    assert_eq!(recent.len(), 7);
    assert_eq!(source, original);
}

#[test]
fn oversized_file_observations_survive_in_both_summary_directions() {
    let mut cfg = summary_config(&config());
    cfg.context_window = 4096;
    let observation = format!("FALKE-739 {} 17.4 C", "日🌍".repeat(3000));
    let mut result = result("lab", "read", &observation, false);
    result["details"] = json!({"revision":"r-56"});
    let source = [call(&["lab"]), result];
    for order in [SummaryOrder::Append, SummaryOrder::Prepend] {
        let input = order.prepare(&source, "", &cfg).unwrap();
        let mut remaining = input.as_str();
        let mut parts = Vec::new();
        while !remaining.is_empty() {
            let prompt = order.next_prompt(&mut remaining, "", &cfg).unwrap();
            parts.push(prompt.rsplit_once('\n').unwrap().1.to_owned());
        }
        assert!(parts.len() > 1);
        if matches!(order, SummaryOrder::Prepend) {
            parts.reverse();
        }
        let restored: Vec<Value> = serde_json::from_str(&parts.concat()).unwrap();
        assert_eq!(restored, source);
    }
}

#[test]
fn summary_keeps_reference_docs_unless_omitting_them_saves_a_segment() {
    let mut read = call(&["reference"]);
    read["content"][0]["name"] = json!("read_plugin_design");
    let source = [
        user(&"Keep this decision. ".repeat(110)),
        read,
        result(
            "reference",
            "read_plugin_design",
            &"Manual.".repeat(200),
            false,
        ),
        user(&"Keep this request. ".repeat(200)),
    ];
    for order in [SummaryOrder::Append, SummaryOrder::Prepend] {
        for (window, expected) in [(8192, 1), (2700, 2)] {
            let mut cfg = summary_config(&config());
            cfg.context_window = window;
            let input = order.prepare(&source, "", &cfg).unwrap();
            assert!(input.contains("Manual."));
            let mut rest = input.as_str();
            for _ in 0..expected {
                assert!(!rest.is_empty());
                order.next_prompt(&mut rest, "", &cfg).unwrap();
            }
            assert!(rest.is_empty());
        }
    }
}

#[test]
fn summary_carries_each_receipt_once_and_keeps_parallel_results_with_the_call() {
    let details = json!({"revision":"rev-123","pluginId":"inbox"});
    let mut write = result("save", "write", &details.to_string(), false);
    write["details"] = details;
    let mut requests = call(&["save", "read", "send"]);
    requests["content"][0]["name"] = json!("write");
    requests["content"][2]["name"] = json!("send");
    let group = vec![
        requests,
        write,
        result("read", "read", &"Access denied.".repeat(80), true),
        result("send", "send", "Delivery unknown", true),
    ];
    let mut cfg = summary_config(&config());
    cfg.context_window = 2200;
    let mut source = vec![user(&"A".repeat(2200))];
    source.extend(group);
    source.push(user(&"B".repeat(2200)));
    let input = summary_source(&source, false);
    assert_eq!(input.matches("rev-123").count(), 1);
    for order in [SummaryOrder::Append, SummaryOrder::Prepend] {
        let mut remaining = input.as_str();
        let mut batches = 0;
        while !remaining.is_empty() {
            let prompt = order
                .next_prompt(&mut remaining, "Prior decision", &cfg)
                .unwrap();
            if prompt.contains("rev-123") {
                assert!(prompt.contains("Delivery unknown"));
                assert!(prompt.contains(&"Access denied.".repeat(80)));
                assert!(prompt.contains("toolCall"));
                batches += 1;
            }
        }
        assert_eq!(batches, 1);
    }
}

#[test]
fn a_fitting_context_keeps_older_reference_docs_and_file_values_intact() {
    let mut cfg = config();
    cfg.context_window = 8192;
    let mut source = vec![user("Original")];
    for name in ["read_plugin_development", "read"] {
        source.push(call(&[name]));
        source.push(result(name, name, &"Original value.".repeat(300), false));
    }
    source.push(user("Continue"));
    let (main, boundary, _) = plan(&source, None, &cfg, &[]);
    assert_eq!(boundary, None);
    assert_eq!(main, source);
}

#[test]
fn only_technical_references_can_be_omitted_to_avoid_a_summary() {
    for (name, error, masked) in [
        ("read", false, false),
        ("read_revision", false, false),
        ("read_plugin_source", false, false),
        ("read_conversation", false, false),
        ("grep", false, false),
        ("read_plugin_design", false, true),
        ("read_plugin_development", true, false),
        ("read_plugin_development", false, true),
        ("write", false, false),
        ("read", true, false),
        ("plugin", false, false),
        ("inspect_plugin", false, false),
    ] {
        let source = vec![
            user("Original"),
            call(&["old"]),
            result("old", name, &"Observation".repeat(1000), error),
            user("Current request"),
        ];
        let original = source.clone();
        let (messages, boundary, _) = plan(&source, None, &config(), &[]);
        assert_eq!(
            messages[2]["content"][0]["text"]
                .as_str()
                .unwrap()
                .contains(OMITTED),
            masked
        );
        assert_eq!(messages[2]["details"], source[2]["details"]);
        assert_eq!(messages.last(), source.last());
        assert_eq!(boundary.is_none(), masked);
        assert_eq!(source, original);
    }
}

#[test]
fn summary_preserves_attachment_references_but_not_inline_image_data() {
    let mut read = result("image", "read_plugin_design", "See attachment", false);
    read["content"] = json!([
        {"type":"image","data":"attachment:diagram","mimeType":"image/png"},
        {"type":"image","data":"inline-bytes","mimeType":"image/png"}
    ]);
    let text = summary_source(&[read], true);
    assert!(text.contains("attachment:diagram"));
    assert!(!text.contains("inline-bytes"));
}

#[test]
fn image_sizing_does_not_depend_on_base64_and_old_screenshots_keep_receipts() {
    let mut source = vec![
        user("Original"),
        call(&["image"]),
        result("image", "write", "Receipt", false),
        user("Latest"),
    ];
    source[2]["content"]
        .as_array_mut()
        .unwrap()
        .push(json!({"type":"image","data":"image-bytes","mimeType":"image/png"}));
    let (messages, boundary, _) = plan(&source, None, &config(), &[]);
    assert_eq!(messages[2]["content"][0]["text"], "Receipt");
    assert_eq!(messages[2]["content"][1]["text"], OMITTED);
    assert_eq!(messages[2]["details"], source[2]["details"]);
    source[2]["content"][1]["data"] = json!("x".repeat(100000));
    assert_eq!(plan(&source, None, &config(), &[]).1, boundary);
}

#[test]
fn retention_boundaries_do_not_split_parallel_tool_batches() {
    let source = vec![
        user("Earlier"),
        call(&["one", "two"]),
        result("one", "write", &"x".repeat(2000), false),
        result("two", "write", "short", false),
        user("Latest"),
    ];
    let mut cfg = config();
    cfg.context_window = 256;
    cfg.max_tokens = 64;
    let (_, boundary, _) = plan(&source, None, &cfg, &[]);
    assert_eq!(boundary, Some(4));

    let mut fitting = source;
    fitting[0] = user(&"Earlier".repeat(200));
    fitting[2] = result("one", "write", "short", false);
    let (_, boundary, _) = plan(&fitting, None, &cfg, &[]);
    assert_eq!(boundary, Some(1));
}

#[test]
fn an_unchanged_checkpoint_and_only_active_request_are_not_summarized_again() {
    let source = vec![
        user("Earlier"),
        call(&["old"]),
        result("old", "write", "Completed", false),
        user(&"Current".repeat(2000)),
    ];
    let checkpoint = Checkpoint {
        source_count: 3,
        summary: "Completed earlier effects".into(),
        run_id: "run".into(),
    };
    assert_eq!(plan(&source, Some(&checkpoint), &config(), &[]).1, None);
    assert_eq!(
        plan(&[user(&"Active".repeat(2000))], None, &config(), &[]).1,
        None
    );
}
