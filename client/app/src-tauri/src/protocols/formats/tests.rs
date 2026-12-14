use super::{INVALID, LIMIT, MAX_BYTES, MAX_DEPTH, process};
use serde_json::{Value, json};

fn parse(group: &str, source: &str) -> super::Result<Value> {
    process(json!({"action":format!("{group}.parse"),"input":{"source":source}}))
}

fn stringify(group: &str, document: Value) -> super::Result<String> {
    let input = if group == "xml" {
        json!({"root":document})
    } else {
        json!({"document":document})
    };
    process(json!({"action":format!("{group}.stringify"),"input":input}))?
        .as_str()
        .map(str::to_owned)
        .ok_or(INVALID)
}

#[test]
fn xml_preserves_expanded_names_and_mixed_text() -> super::Result<()> {
    let root = parse(
        "xml",
        r#"<?xml version="1.0"?><d:prop xmlns:d="DAV:" xmlns="urn:test" d:id="&quot; &amp;" id="1" xml:lang="en">before &amp; <![CDATA[<中>]]><child/> after<plain xmlns=""/></d:prop>"#,
    )?;
    assert_eq!(
        root,
        json!({"name":"prop", "namespace":"DAV:","attributes":[
        {"name":"id","namespace":"DAV:","value":"\" &"},{"name":"id","value":"1"},
        {"name":"lang","namespace":"http://www.w3.org/XML/1998/namespace","value":"en"}],
        "children":["before & <中>",{"name":"child","namespace":"urn:test"}," after",{"name":"plain"}]})
    );
    let source = stringify("xml", root.clone())?;
    assert!(source.contains("&lt;中&gt;"));
    assert_eq!(parse("xml", &source)?, root);
    Ok(())
}

#[test]
fn xml_rejects_dtd_invalid_names_and_namespace_collisions() {
    for source in [
        "<!DOCTYPE a><a/>",
        "<!DOCTYPE a [<!ENTITY x SYSTEM 'file:///invalid'>]><a>&x;</a>",
        "<a>&x;</a>",
        "<a></b>",
        "<p:a/>",
        "<a/><b/>",
        "<a xmlns:x='u' xmlns:y='u' x:n='1' y:n='2'/>",
    ] {
        assert_eq!(parse("xml", source), Err(INVALID), "{source}");
    }
    for root in [
        json!({"name":"x:y"}),
        json!({"name":"a/><b"}),
        json!({"name":"a","children":["\0"]}),
        json!({"name":"a","attributes":[{"name":"xmlns","value":"urn:test"}]}),
        json!({"name":"a","unexpected":true}),
    ] {
        assert_eq!(stringify("xml", root), Err(INVALID));
    }
}

#[test]
fn calendar_keeps_time_zones_recurrence_and_extensions() -> super::Result<()> {
    let source = "BEGIN:VCALENDAR\nVERSION:2.0\nPRODID:test\nBEGIN:VTIMEZONE\nTZID:Europe/Berlin\nBEGIN:STANDARD\nTZOFFSETTO:+0100\nEND:STANDARD\nEND:VTIMEZONE\nBEGIN:VEVENT\nDTSTART;TZID=Europe/Berlin:20261101T093000\nRRULE:FREQ=WEEKLY;BYDAY=MO,WE\nSUMMARY:Meet\\, talk\\; plan\\nnext\nX-EXAMPLE;X-NAME=\"A,B:C\":a\\;b,c\nEND:VEVENT\nEND:VCALENDAR\n";
    let doc = parse("icalendar", source)?;
    assert_eq!(doc["components"][0]["components"][0]["name"], "STANDARD");
    let props = &doc["components"][1]["properties"];
    assert_eq!(
        props[0],
        json!({"name":"DTSTART","parameters":[{"name":"TZID","values":["Europe/Berlin"]}],"value":"20261101T093000"})
    );
    assert_eq!(props[1]["value"], "FREQ=WEEKLY;BYDAY=MO,WE");
    assert_eq!(props[2]["value"], "Meet, talk; plan\nnext");
    assert_eq!(props[3]["value"], "a\\;b,c");
    let written = stringify("icalendar", doc.clone())?;
    assert_eq!(written, source.replace('\n', "\r\n"));
    assert_eq!(parse("icalendar", &written)?, doc);
    Ok(())
}

#[test]
fn card_preserves_groups_parameters_and_folds_by_octet() -> super::Result<()> {
    let mut doc = parse(
        "vcard",
        "BEGIN:VCARD\r\nVERSION:4.0\r\nFN:Zo\r\n ë\r\nN:Test;Zoë;;;\r\nitem1.EMAIL;TYPE=work,internet;X-NAME=\"A^'s, B\":a@example.org\r\nEND:VCARD\r\n",
    )?;
    assert_eq!(doc["properties"][1]["value"], "Zoë");
    assert_eq!(
        doc["properties"][3],
        json!({"name":"EMAIL","group":"ITEM1","parameters":[{"name":"TYPE","values":["work","internet"]},{"name":"X-NAME","values":["A\"s, B"]}],"value":"a@example.org"})
    );
    doc["properties"][1]["value"] = json!(format!(" {}, A;B\\C\nD", "🚲".repeat(60)));
    let source = stringify("vcard", doc.clone())?;
    assert!(source.contains("\r\n "));
    assert!(source.lines().all(|l| l.len() <= 75));
    assert!(source.contains("\\, A\\;B\\\\C\\nD"));
    assert_eq!(parse("vcard", &source)?, doc);
    Ok(())
}

#[test]
fn rejects_malformed_documents_and_content_line_injection() {
    for source in [
        "",
        "BEGIN:VCARD\nEND:VCARD",
        "BEGIN:VCARD\nVERSION:2.0\nEND:VCARD",
        "BEGIN:VCARD\nVERSION:4.0\nEND:VEVENT",
        "BEGIN:VCARD\nVERSION:3.0\nFN;P=\"missing:Jane\nEND:VCARD",
        "BEGIN:VCARD\nVERSION:3.0\nINVALID\nEND:VCARD",
        "BEGIN:VCARD\nVERSION:3.0\nEND:VCARD\nFN:outside",
    ] {
        assert!(parse("vcard", source).is_err(), "{source}");
    }
    assert!(
        parse(
            "icalendar",
            "BEGIN:VCALENDAR\nVERSION:2.0\nBEGIN:VEVENT\nEND:VCALENDAR"
        )
        .is_err()
    );
    for bad in [
        json!({"name":"BEGIN","value":"VCARD"}),
        json!({"name":"EMAIL","value":"a@example.org\nEND:VCARD"}),
        json!({"name":"FN","value":"x","parameters":[{"name":"P","values":[]}]}),
        json!({"name":"FN","value":"x","extra":1}),
    ] {
        let doc = json!({"name":"VCARD","properties":[{"name":"VERSION","value":"3.0"},bad]});
        assert_eq!(stringify("vcard", doc), Err(INVALID));
    }
    assert_eq!(
        process(json!({"action":"xml.parse","input":{"source":"<a/>","extra":true}})),
        Err(INVALID)
    );
}

#[test]
fn limits_apply_in_both_directions() {
    let deep = format!(
        "{}{}",
        "<a>".repeat(MAX_DEPTH + 1),
        "</a>".repeat(MAX_DEPTH + 1)
    );
    assert_eq!(parse("xml", &deep), Err(LIMIT));
    let root = (0..MAX_DEPTH).fold(
        json!({"name":"a"}),
        |child, _| json!({"name":"a","children":[child]}),
    );
    assert_eq!(stringify("xml", root), Err(LIMIT));
    let calendar = format!(
        "BEGIN:VCALENDAR\nVERSION:2.0\n{}",
        "BEGIN:X-TEST\n".repeat(MAX_DEPTH)
    );
    assert_eq!(parse("icalendar", &calendar), Err(LIMIT));
    for format in ["xml", "icalendar", "vcard"] {
        assert_eq!(parse(format, &"x".repeat(MAX_BYTES + 1)), Err(LIMIT));
    }
    assert_eq!(
        stringify(
            "xml",
            json!({"name":"root","children":["&".repeat(MAX_BYTES/4)]})
        ),
        Err(LIMIT)
    );
}
