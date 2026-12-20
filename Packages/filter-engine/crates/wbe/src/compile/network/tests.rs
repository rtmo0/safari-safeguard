use super::*;
use crate::ast::{MethodList, NetworkRule, ResourceTypes as RT};
use crate::compile::Tiered;
use crate::webkit::{to_json, WkRule};

const V15: SafariVersion = SafariVersion::new(15, 4);
const V14: SafariVersion = SafariVersion::new(14, 0);
const V13: SafariVersion = SafariVersion::new(13, 0);
const V26: SafariVersion = SafariVersion::new(26, 0);

/// Parses the pattern forms used in these tests: `||host^path`, `|left`,
/// `plain`, `/regex/`, and a trailing `|`.
fn pat(s: &str) -> Pattern {
    let mut body = s;
    let right_anchored = body.len() > 1 && body.ends_with('|') && !body.starts_with("/");
    if right_anchored {
        body = &body[..body.len() - 1];
    }
    let (kind, body) = if let Some(rest) = body.strip_prefix("||") {
        (PatternKind::Hostname, rest)
    } else if let Some(rest) = body.strip_prefix('|') {
        (PatternKind::Left, rest)
    } else if body.len() > 2 && body.starts_with('/') && body.ends_with('/') {
        (PatternKind::Regex, &body[1..body.len() - 1])
    } else {
        (PatternKind::Plain, body)
    };
    Pattern {
        kind,
        body: body.to_string(),
        right_anchored,
    }
}

/// A block from uBO text. Options after `$` are not parsed: tests set
/// them on the struct.
fn net(s: &str) -> NetworkRule {
    let s = s.trim_start_matches("@@");
    let pattern = match s.rfind('$') {
        Some(i) if !s.ends_with('/') => &s[..i],
        _ => s,
    };
    NetworkRule {
        pattern: pat(pattern),
        raw: s.into(),
        ..Default::default()
    }
}

fn exc(s: &str) -> NetworkRule {
    NetworkRule {
        exception: true,
        ..net(s)
    }
}

fn hosts(v: &[&str]) -> Vec<DomainMatcher> {
    v.iter()
        .map(|h| DomainMatcher::Hostname(h.to_string()))
        .collect()
}

fn list(include: &[&str], exclude: &[&str]) -> DomainList {
    DomainList {
        include: hosts(include),
        exclude: hosts(exclude),
    }
}

fn run(rules: &[NetworkRule], v: SafariVersion) -> (Vec<Tiered>, Stats) {
    let mut ctx = Context::default();
    rules.iter().for_each(|r| ctx.add(r));
    let mut out = Emitted::default();
    let mut stats = Stats::default();
    for rule in rules {
        emit_rule(&ctx, v, rule.clone(), &mut out, &mut stats);
    }
    dedupe_and_merge(&mut out);
    (out.tiered(), stats)
}

fn json(out: &[Tiered]) -> String {
    let rules: Vec<WkRule> = out.iter().map(|t| t.rule.clone()).collect();
    to_json(&rules)
}

fn tiers(out: &[Tiered]) -> Vec<Tier> {
    out.iter().map(|t| t.tier).collect()
}

/// `expect` with its domain lists as `emit` writes them for `v`: from
/// Safari 15, `if-domain` and `unless-domain` become top-URL regexes.
fn as_written(expect: &str, v: SafariVersion) -> String {
    if !v.at_least(15, 0) {
        return expect.into();
    }
    let mut rules: Vec<WkRule> = serde_json::from_str(expect).expect("expected JSON");
    let urls = |list: Option<Vec<String>>| {
        list.map(|l| l.iter().map(|d| host_top_url(d).unwrap()).collect())
    };
    for r in &mut rules {
        let t = &mut r.trigger;
        if let Some(list) = urls(t.if_domain.take()) {
            t.if_top_url = Some(list);
        }
        if let Some(list) = urls(t.unless_domain.take()) {
            t.unless_top_url = Some(list);
        }
    }
    to_json(&rules)
}

/// Asserts the JSON (domain lists as `as_written`) and the drop count,
/// and returns the rules for other checks.
fn check(rules: &[NetworkRule], v: SafariVersion, expect: &str) -> Vec<Tiered> {
    let (out, stats) = run(rules, v);
    assert_eq!(json(&out), as_written(expect, v));
    assert!(
        stats.dropped.is_empty(),
        "unexpected drops: {:?}",
        stats.dropped
    );
    out
}

fn drop_reason(rules: &[NetworkRule], v: SafariVersion) -> Vec<String> {
    let (out, stats) = run(rules, v);
    assert!(out.is_empty(), "expected no output, got {}", json(&out));
    stats.dropped.keys().cloned().collect()
}

#[test]
fn plain_host_block_excludes_top_level_document() {
    // Safari Content Blockers have no strict-blocking interstitial (#1234),
    // so untyped `||host^` never targets top-level navigation.
    check(
        &[net("||ads.example.com^")],
        V15,
        r#"[{"trigger":{"url-filter":"^[a-z]+://([a-z0-9._-]+\\.)?ads\\.example\\.com[/:?#]","resource-type":["image","style-sheet","script","font","raw","media"]},"action":{"type":"block"}},{"trigger":{"url-filter":"^[a-z]+://([a-z0-9._-]+\\.)?ads\\.example\\.com[/:?#]","resource-type":["document"],"load-context":["child-frame"]},"action":{"type":"block"}}]"#,
    );
    check(
        &[net("||ads.example.com^")],
        V26,
        r#"[{"trigger":{"url-filter":"^[a-z]+://([a-z0-9._-]+\\.)?ads\\.example\\.com[/:?#]","resource-type":["child-document","image","style-sheet","script","font","raw","media"]},"action":{"type":"block"}}]"#,
    );
}

#[test]
fn host_exception_never_cancels_top_level_document_or_hides() {
    check(
        &[exc("@@||cdn.x.com^")],
        V15,
        r#"[{"trigger":{"url-filter":"^[a-z]+://([a-z0-9._-]+\\.)?cdn\\.x\\.com[/:?#]","resource-type":["image","style-sheet","script","font","raw","media"]},"action":{"type":"ignore-previous-rules"}},{"trigger":{"url-filter":"^[a-z]+://([a-z0-9._-]+\\.)?cdn\\.x\\.com[/:?#]","resource-type":["document"],"load-context":["child-frame"]},"action":{"type":"ignore-previous-rules"}}]"#,
    );
    check(
        &[exc("@@||cdn.x.com^")],
        V26,
        r#"[{"trigger":{"url-filter":"^[a-z]+://([a-z0-9._-]+\\.)?cdn\\.x\\.com[/:?#]","resource-type":["child-document","image","style-sheet","script","font","raw","media"]},"action":{"type":"ignore-previous-rules"}}]"#,
    );
    for block in ["||x.com^", "||cdn.x.com^", "||a.cdn.x.com^"] {
        let (out, _) = run(&[net(block), exc("@@||cdn.x.com^")], V26);
        assert!(
            out.iter().all(|t| t.rule.trigger.resource_type.as_ref().is_some_and(|rt| !rt.contains(&WkResourceType::Document) && !rt.contains(&WkResourceType::TopDocument))),
            "{block}"
        );
    }
}

#[test]
fn path_block_default_types() {
    check(
        &[net("||ads.example.com/x")],
        V15,
        r#"[{"trigger":{"url-filter":"^[a-z]+://([a-z0-9._-]+\\.)?ads\\.example\\.com/x","resource-type":["image","style-sheet","script","font","raw","media"]},"action":{"type":"block"}},{"trigger":{"url-filter":"^[a-z]+://([a-z0-9._-]+\\.)?ads\\.example\\.com/x","resource-type":["document"],"load-context":["child-frame"]},"action":{"type":"block"}}]"#,
    );
    check(
        &[net("||ads.example.com/x")],
        V26,
        r#"[{"trigger":{"url-filter":"^[a-z]+://([a-z0-9._-]+\\.)?ads\\.example\\.com/x","resource-type":["child-document","image","style-sheet","script","font","raw","media"]},"action":{"type":"block"}}]"#,
    );
}

#[test]
fn default_types_on_safari_14_use_raw_and_no_documents() {
    check(
        &[net("||ads.com/x")],
        V14,
        r#"[{"trigger":{"url-filter":"^[a-z]+://([a-z0-9._-]+\\.)?ads\\.com/x","resource-type":["image","style-sheet","script","font","raw","media"]},"action":{"type":"block"}}]"#,
    );
}

#[test]
fn explicit_script_type() {
    check(
        &[NetworkRule {
            types: RT::SCRIPT,
            ..net("||cdn.com/ads.js")
        }],
        V15,
        r#"[{"trigger":{"url-filter":"^[a-z]+://([a-z0-9._-]+\\.)?cdn\\.com/ads\\.js","resource-type":["script"]},"action":{"type":"block"}}]"#,
    );
}

#[test]
fn xhr_maps_to_fetch_on_15_and_raw_before() {
    let rule = NetworkRule {
        types: RT::XHR,
        ..net("||t.com^")
    };
    check(
        std::slice::from_ref(&rule),
        V15,
        r#"[{"trigger":{"url-filter":"^[a-z]+://([a-z0-9._-]+\\.)?t\\.com[/:?#]","resource-type":["fetch"]},"action":{"type":"block"}}]"#,
    );
    check(
        std::slice::from_ref(&rule),
        V13,
        r#"[{"trigger":{"url-filter":"^[a-z]+://([a-z0-9._-]+\\.)?t\\.com[/:?#]","resource-type":["raw"]},"action":{"type":"block"}}]"#,
    );
}

#[test]
fn object_and_other_share_one_type_and_websocket_is_gated() {
    let rule = NetworkRule {
        types: RT::OBJECT | RT::OTHER | RT::WEBSOCKET,
        ..net("||t.com^")
    };
    check(
        std::slice::from_ref(&rule),
        V15,
        r#"[{"trigger":{"url-filter":"^[a-z]+://([a-z0-9._-]+\\.)?t\\.com[/:?#]","resource-type":["websocket","other"]},"action":{"type":"block"}}]"#,
    );
    check(
        std::slice::from_ref(&rule),
        V14,
        r#"[{"trigger":{"url-filter":"^[a-z]+://([a-z0-9._-]+\\.)?t\\.com[/:?#]","resource-type":["raw"]},"action":{"type":"block"}}]"#,
    );
}

#[test]
fn ping_needs_safari_14() {
    let rule = NetworkRule {
        types: RT::PING,
        ..net("||t.com^")
    };
    check(
        std::slice::from_ref(&rule),
        V14,
        r#"[{"trigger":{"url-filter":"^[a-z]+://([a-z0-9._-]+\\.)?t\\.com[/:?#]","resource-type":["ping"]},"action":{"type":"block"}}]"#,
    );
    assert_eq!(drop_reason(std::slice::from_ref(&rule), V13), ["dnr:type"]);
}

#[test]
fn subdocument_block_uses_child_frame_on_15_and_child_document_on_26() {
    let rule = NetworkRule {
        types: RT::FRAME,
        ..net("||frames.com^")
    };
    check(
        std::slice::from_ref(&rule),
        V15,
        r#"[{"trigger":{"url-filter":"^[a-z]+://([a-z0-9._-]+\\.)?frames\\.com[/:?#]","resource-type":["document"],"load-context":["child-frame"]},"action":{"type":"block"}}]"#,
    );
    check(
        std::slice::from_ref(&rule),
        V26,
        r#"[{"trigger":{"url-filter":"^[a-z]+://([a-z0-9._-]+\\.)?frames\\.com[/:?#]","resource-type":["child-document"]},"action":{"type":"block"}}]"#,
    );
    assert_eq!(
        drop_reason(std::slice::from_ref(&rule), V14),
        ["dnr:document-needs-safari-15"]
    );
}

#[test]
fn document_block_uses_top_frame_on_15_and_top_document_on_26() {
    let rule = NetworkRule {
        types: RT::DOC,
        ..net("||top.com^")
    };
    check(
        std::slice::from_ref(&rule),
        V15,
        r#"[{"trigger":{"url-filter":"^[a-z]+://([a-z0-9._-]+\\.)?top\\.com[/:?#]","resource-type":["document"],"load-context":["top-frame"]},"action":{"type":"block"}}]"#,
    );
    check(
        std::slice::from_ref(&rule),
        V26,
        r#"[{"trigger":{"url-filter":"^[a-z]+://([a-z0-9._-]+\\.)?top\\.com[/:?#]","resource-type":["top-document"]},"action":{"type":"block"}}]"#,
    );
}

#[test]
fn document_and_frame_together_need_no_context() {
    let rule = NetworkRule {
        types: RT::DOC | RT::FRAME | RT::SCRIPT,
        ..net("||x.com^")
    };
    check(
        std::slice::from_ref(&rule),
        V15,
        r#"[{"trigger":{"url-filter":"^[a-z]+://([a-z0-9._-]+\\.)?x\\.com[/:?#]","resource-type":["document","script"]},"action":{"type":"block"}}]"#,
    );
}

#[test]
fn all_types_keeps_documents_and_drops_popups() {
    let rule = NetworkRule {
        types: RT::all(),
        ..net("||x.com^")
    };
    let (out, _) = run(std::slice::from_ref(&rule), V15);
    assert_eq!(out.len(), 1, "{}", json(&out));
    assert!(json(&out).contains(r#""document","#) || json(&out).contains(r#""document"]"#));
    assert!(!json(&out).contains("popup"));
}

#[test]
fn negated_types_come_off_the_default() {
    let rule = NetworkRule {
        negated_types: RT::IMAGE,
        ..net("||x.com^")
    };
    let (out, _) = run(std::slice::from_ref(&rule), V15);
    assert!(!json(&out).contains("image"));
    assert!(json(&out).contains("script"));
}

#[test]
fn popup_only_block_is_dropped() {
    assert_eq!(
        drop_reason(
            &[NetworkRule {
                types: RT::POPUP,
                ..net("||x.com^")
            }],
            V15
        ),
        ["dnr:popup"]
    );
}

#[test]
fn popup_exception_is_a_no_op() {
    let (out, stats) = run(
        &[NetworkRule {
            types: RT::POPUP,
            ..exc("@@||x.com^")
        }],
        V15,
    );
    assert!(out.is_empty());
    assert!(stats.dropped.is_empty());
}

#[test]
fn third_party_and_first_party_load_type() {
    let third = NetworkRule {
        party: Party::Third,
        ..net("||t.com/x")
    };
    let first = NetworkRule {
        party: Party::First,
        types: RT::SCRIPT,
        ..net("||t.com^")
    };
    check(
        &[third, first],
        V15,
        r#"[{"trigger":{"url-filter":"^[a-z]+://([a-z0-9._-]+\\.)?t\\.com/x","resource-type":["image","style-sheet","script","font","raw","media"],"load-type":["third-party"]},"action":{"type":"block"}},{"trigger":{"url-filter":"^[a-z]+://([a-z0-9._-]+\\.)?t\\.com/x","resource-type":["document"],"load-type":["third-party"],"load-context":["child-frame"]},"action":{"type":"block"}},{"trigger":{"url-filter":"^[a-z]+://([a-z0-9._-]+\\.)?t\\.com[/:?#]","resource-type":["script"],"load-type":["first-party"]},"action":{"type":"block"}}]"#,
    );
}

#[test]
fn strict_party_blocks_are_dropped_and_exceptions_widen() {
    let strict = NetworkRule {
        party: Party::StrictThird,
        types: RT::SCRIPT,
        ..net("||t.com^")
    };
    assert_eq!(
        drop_reason(std::slice::from_ref(&strict), V15),
        ["dnr:strict-party"]
    );
    let widened = NetworkRule {
        party: Party::StrictThird,
        types: RT::SCRIPT,
        ..exc("@@||t.com^")
    };
    check(
        std::slice::from_ref(&widened),
        V15,
        r#"[{"trigger":{"url-filter":"^[a-z]+://([a-z0-9._-]+\\.)?t\\.com[/:?#]","resource-type":["script"]},"action":{"type":"ignore-previous-rules"}}]"#,
    );
}

#[test]
fn match_case_sets_case_sensitive_flag() {
    check(
        &[NetworkRule {
            match_case: true,
            types: RT::SCRIPT,
            ..net("/Ads[0-9]+\\.js/")
        }],
        V15,
        r#"[{"trigger":{"url-filter":"Ads[0-9]+\\.js","url-filter-is-case-sensitive":true,"resource-type":["script"]},"action":{"type":"block"}}]"#,
    );
}

#[test]
fn important_block_uses_its_own_tier() {
    let rule = NetworkRule {
        important: true,
        types: RT::SCRIPT,
        ..net("||x.com^")
    };
    let out = check(
        std::slice::from_ref(&rule),
        V15,
        r#"[{"trigger":{"url-filter":"^[a-z]+://([a-z0-9._-]+\\.)?x\\.com[/:?#]","resource-type":["script"]},"action":{"type":"block"}}]"#,
    );
    assert_eq!(tiers(&out), [Tier::ImportantBlock]);
}

#[test]
fn exception_is_ignore_previous_at_exception_tier() {
    let out = check(
        &[NetworkRule {
            types: RT::SCRIPT,
            ..exc("@@||x.com^")
        }],
        V15,
        r#"[{"trigger":{"url-filter":"^[a-z]+://([a-z0-9._-]+\\.)?x\\.com[/:?#]","resource-type":["script"]},"action":{"type":"ignore-previous-rules"}}]"#,
    );
    assert_eq!(tiers(&out), [Tier::Exception]);
}

#[test]
fn exception_with_no_types_uses_default_set() {
    let out = check(
        &[exc("@@||x.com/x")],
        V15,
        r#"[{"trigger":{"url-filter":"^[a-z]+://([a-z0-9._-]+\\.)?x\\.com/x","resource-type":["image","style-sheet","script","font","raw","media"]},"action":{"type":"ignore-previous-rules"}},{"trigger":{"url-filter":"^[a-z]+://([a-z0-9._-]+\\.)?x\\.com/x","resource-type":["document"],"load-context":["child-frame"]},"action":{"type":"ignore-previous-rules"}}]"#,
    );
    assert_eq!(tiers(&out), [Tier::Exception, Tier::Exception]);
}

#[test]
fn redirect_block_is_native_and_rule_only_is_dropped() {
    let native = NetworkRule {
        action: NetworkAction::Redirect {
            resource: "noop.js".into(),
            rule_only: false,
        },
        types: RT::SCRIPT,
        ..net("||x.com^")
    };
    check(
        std::slice::from_ref(&native),
        V15,
        r#"[{"trigger":{"url-filter":"^[a-z]+://([a-z0-9._-]+\\.)?x\\.com[/:?#]","resource-type":["script"]},"action":{"type":"block"}}]"#,
    );
    let rule_only = NetworkRule {
        action: NetworkAction::Redirect {
            resource: "noop.js".into(),
            rule_only: true,
        },
        ..net("||x.com^")
    };
    assert_eq!(
        drop_reason(std::slice::from_ref(&rule_only), V15),
        ["dnr:redirect-rule"]
    );
}

#[test]
fn non_native_actions_are_dropped_including_exceptions() {
    let cases = [
        (
            NetworkAction::RemoveParam(Some("utm_source".into())),
            "dnr:removeparam",
        ),
        (
            NetworkAction::Csp(Some("script-src 'none'".into())),
            "dnr:csp",
        ),
        (
            NetworkAction::Permissions(Some("camera=()".into())),
            "dnr:permissions",
        ),
        (
            NetworkAction::Other {
                option: "urlskip".into(),
                value: Some("x".into()),
            },
            "dnr:urlskip",
        ),
    ];
    for (action, reason) in cases {
        let block = NetworkRule {
            action: action.clone(),
            ..net("||x.com^")
        };
        let except = NetworkRule {
            action,
            ..exc("@@||x.com^")
        };
        assert_eq!(drop_reason(std::slice::from_ref(&block), V15), [reason]);
        assert_eq!(drop_reason(std::slice::from_ref(&except), V15), [reason]);
    }
}

#[test]
fn domain_include_becomes_if_domain_with_subdomains() {
    check(
        &[NetworkRule {
            from: list(&["a.com", "b.org"], &[]),
            types: RT::SCRIPT,
            ..net("||t.com^")
        }],
        V15,
        r#"[{"trigger":{"url-filter":"^[a-z]+://([a-z0-9._-]+\\.)?t\\.com[/:?#]","resource-type":["script"],"if-domain":["*a.com","*b.org"]},"action":{"type":"block"}}]"#,
    );
}

#[test]
fn domains_are_anchored_top_urls_from_safari_15() {
    let rule = NetworkRule { from: list(&["a.com"], &["b.a.com"]), ..exc("@@||t.com^$script") };
    let (old, _) = run(std::slice::from_ref(&rule), V14);
    assert!(json(&old).contains(r#""if-domain":["*a.com"]"#), "{}", json(&old));
    let (new, _) = run(std::slice::from_ref(&rule), V15);
    assert!(json(&new).contains(r#""if-top-url":["^[a-z]+://([a-z0-9._-]+\\.)?a\\.com[/:?#]"]"#), "{}", json(&new));
    let block = NetworkRule { from: list(&[], &["a.com"]), types: RT::SCRIPT, ..net("||t.com^") };
    let (new, _) = run(&[block], V15);
    assert!(json(&new).contains(r#""unless-top-url":["^[a-z]+://([a-z0-9._-]+\\.)?a\\.com[/:?#]"]"#), "{}", json(&new));
}

#[test]
fn domain_lists_in_different_top_forms_do_not_merge() {
    // At Safari 15 an ASCII list is written as if-top-url and a non-ASCII
    // one as if-domain. The two have the same base, but must stay apart.
    let ascii = NetworkRule { from: list(&["a.com"], &[]), types: RT::SCRIPT, ..net("||t.com^") };
    let unicode = NetworkRule { from: list(&["bücher.de"], &[]), types: RT::SCRIPT, ..net("||t.com^") };
    let (out, _) = run(&[ascii, unicode], V15);
    let out = json(&out);
    assert_eq!(out.matches(r#""trigger""#).count(), 2, "{out}");
    assert!(out.contains(r#""if-top-url":["^[a-z]+://([a-z0-9._-]+\\.)?a\\.com[/:?#]"]"#), "{out}");
    assert!(out.contains(r#""if-domain":["*bücher.de"]"#), "{out}");
}

#[test]
fn domain_exclude_becomes_unless_domain() {
    check(
        &[NetworkRule {
            from: list(&[], &["a.com"]),
            types: RT::SCRIPT,
            ..net("||t.com^")
        }],
        V15,
        r#"[{"trigger":{"url-filter":"^[a-z]+://([a-z0-9._-]+\\.)?t\\.com[/:?#]","resource-type":["script"],"unless-domain":["*a.com"]},"action":{"type":"block"}}]"#,
    );
}

#[test]
fn include_plus_exclude_drops_block_and_widens_exception() {
    let block = NetworkRule {
        from: list(&["a.com"], &["b.a.com"]),
        types: RT::SCRIPT,
        ..net("||t.com^")
    };
    assert_eq!(
        drop_reason(std::slice::from_ref(&block), V15),
        ["dnr:domain"]
    );
    let except = NetworkRule {
        from: list(&["a.com"], &["b.a.com"]),
        types: RT::SCRIPT,
        ..exc("@@||t.com^")
    };
    check(
        std::slice::from_ref(&except),
        V15,
        r#"[{"trigger":{"url-filter":"^[a-z]+://([a-z0-9._-]+\\.)?t\\.com[/:?#]","resource-type":["script"],"if-domain":["*a.com"]},"action":{"type":"ignore-previous-rules"}}]"#,
    );
}

#[test]
fn entity_domain_uses_if_top_url() {
    let rule = NetworkRule {
        from: DomainList {
            include: vec![DomainMatcher::Entity("google".into())],
            exclude: vec![],
        },
        types: RT::SCRIPT,
        ..net("||t.com^")
    };
    check(
        std::slice::from_ref(&rule),
        V15,
        r#"[{"trigger":{"url-filter":"^[a-z]+://([a-z0-9._-]+\\.)?t\\.com[/:?#]","resource-type":["script"],"if-top-url":["^[a-z]+://([a-z0-9._-]+\\.)?google\\.(com?\\.)?[^:/.]+[/:?#]"]},"action":{"type":"block"}}]"#,
    );
}

#[test]
fn mixed_include_unifies_into_one_if_top_url_trigger() {
    let rule = NetworkRule {
        from: DomainList {
            include: vec![
                DomainMatcher::Hostname("a.com".into()),
                DomainMatcher::Entity("google".into()),
            ],
            exclude: vec![],
        },
        types: RT::SCRIPT,
        ..net("||t.com^")
    };
    let (out, _) = run(std::slice::from_ref(&rule), V15);
    assert_eq!(out.len(), 1);
    let text = json(&out);
    assert!(text.contains(r#""if-top-url":["^[a-z]+://([a-z0-9._-]+\\.)?a\\.com[/:?#]","^[a-z]+://([a-z0-9._-]+\\.)?google\\.(com?\\.)?[^:/.]+[/:?#]"]"#), "{text}");
}

#[test]
fn entity_domains_are_gated_by_version() {
    let rule = NetworkRule {
        from: DomainList {
            include: vec![DomainMatcher::Entity("google".into())],
            exclude: vec![],
        },
        types: RT::SCRIPT,
        ..net("||t.com^")
    };
    assert_eq!(
        drop_reason(std::slice::from_ref(&rule), V14),
        ["dnr:domain"]
    );
}

#[test]
fn regex_domain_include_uses_if_top_url() {
    let rule = NetworkRule {
        from: DomainList {
            include: vec![DomainMatcher::Regex("^ads\\d+".into())],
            exclude: vec![],
        },
        types: RT::SCRIPT,
        ..net("||t.com^")
    };
    let (out, stats) = run(std::slice::from_ref(&rule), V15);
    assert!(stats.dropped.is_empty());
    assert!(
        json(&out).contains(r#""if-top-url":["^[^:]+://ads[0-9]+[^/:?#]*[/:?#]"]"#),
        "{}",
        json(&out)
    );
}

#[test]
fn regex_domain_that_cannot_translate_drops_the_block() {
    let rule = NetworkRule {
        from: DomainList {
            include: vec![DomainMatcher::Regex("(?=a)b".into())],
            exclude: vec![],
        },
        types: RT::SCRIPT,
        ..net("||t.com^")
    };
    assert_eq!(
        drop_reason(std::slice::from_ref(&rule), V15),
        ["dnr:domain"]
    );
}

#[test]
fn exception_with_unconvertible_domain_widens_to_no_condition() {
    let rule = NetworkRule {
        from: DomainList {
            include: vec![DomainMatcher::Regex("(?=a)b".into())],
            exclude: vec![],
        },
        types: RT::SCRIPT,
        ..exc("@@||t.com^")
    };
    check(
        std::slice::from_ref(&rule),
        V15,
        r#"[{"trigger":{"url-filter":"^[a-z]+://([a-z0-9._-]+\\.)?t\\.com[/:?#]","resource-type":["script"]},"action":{"type":"ignore-previous-rules"}}]"#,
    );
}

#[test]
fn to_hostnames_fold_into_url_filters() {
    let rule = NetworkRule {
        to: DomainList {
            include: hosts(&["tracker.com", "t2.net"]),
            exclude: vec![],
        },
        types: RT::SCRIPT,
        ..net("*")
    };
    check(
        std::slice::from_ref(&rule),
        V15,
        r#"[{"trigger":{"url-filter":"^[a-z]+://([a-z0-9._-]+\\.)?tracker\\.com[/:?#]","resource-type":["script"]},"action":{"type":"block"}},{"trigger":{"url-filter":"^[a-z]+://([a-z0-9._-]+\\.)?t2\\.net[/:?#]","resource-type":["script"]},"action":{"type":"block"}}]"#,
    );
    // `@@*$script,to=tracker.com|t2.net` lifts those hosts' scripts, not
    // every script.
    check(
        &[NetworkRule { exception: true, ..rule }],
        V15,
        r#"[{"trigger":{"url-filter":"^[a-z]+://([a-z0-9._-]+\\.)?tracker\\.com[/:?#]","resource-type":["script"]},"action":{"type":"ignore-previous-rules"}},{"trigger":{"url-filter":"^[a-z]+://([a-z0-9._-]+\\.)?t2\\.net[/:?#]","resource-type":["script"]},"action":{"type":"ignore-previous-rules"}}]"#,
    );
}

#[test]
fn to_with_a_specific_pattern_is_dropped_for_blocks() {
    let rule = NetworkRule {
        to: list(&["tracker.com"], &[]),
        ..net("/ads/")
    };
    assert_eq!(drop_reason(std::slice::from_ref(&rule), V15), ["dnr:to"]);
    let except = NetworkRule {
        to: list(&["tracker.com"], &[]),
        types: RT::SCRIPT,
        ..exc("@@/ads/")
    };
    check(
        std::slice::from_ref(&except),
        V15,
        r#"[{"trigger":{"url-filter":"ads","resource-type":["script"]},"action":{"type":"ignore-previous-rules"}}]"#,
    );
}

#[test]
fn denyallow_method_and_runtime_options_drop_blocks() {
    let deny = NetworkRule {
        denyallow: vec!["cdn.com".into()],
        ..net("||x.com^")
    };
    assert_eq!(
        drop_reason(std::slice::from_ref(&deny), V15),
        ["dnr:denyallow"]
    );
    let method = NetworkRule {
        method: MethodList {
            include: vec!["POST".into()],
            exclude: vec![],
        },
        ..net("||x.com^")
    };
    assert_eq!(
        drop_reason(std::slice::from_ref(&method), V15),
        ["dnr:method"]
    );
    let runtime = NetworkRule {
        runtime_only_options: vec!["cname".into()],
        ..net("||x.com^")
    };
    assert_eq!(
        drop_reason(std::slice::from_ref(&runtime), V15),
        ["dnr:runtime-option"]
    );
}

#[test]
fn exceptions_ignore_denyallow_method_and_runtime_options() {
    let rules = [
        NetworkRule {
            denyallow: vec!["cdn.com".into()],
            types: RT::SCRIPT,
            ..exc("@@||x.com^")
        },
        NetworkRule {
            method: MethodList {
                include: vec!["POST".into()],
                exclude: vec![],
            },
            types: RT::SCRIPT,
            ..exc("@@||x.com^")
        },
        NetworkRule {
            runtime_only_options: vec!["ipaddress".into()],
            types: RT::SCRIPT,
            ..exc("@@||x.com^")
        },
    ];
    let (out, stats) = run(&rules, V15);
    assert!(stats.dropped.is_empty());
    // The three exceptions differ only in options that are ignored, so
    // they collapse to one rule.
    assert_eq!(out.len(), 1);
}

#[test]
fn match_all_denyallow_is_a_block_plus_exceptions() {
    let rule = NetworkRule {
        types: RT::SCRIPT,
        party: Party::Third,
        from: list(&["s.com"], &[]),
        denyallow: vec!["a.net".into(), "b.com".into()],
        ..net("*")
    };
    let (out, stats) = run(std::slice::from_ref(&rule), V15);
    assert!(stats.dropped.is_empty());
    // Ahead of every other block, so the exclusions lift only this one.
    assert_eq!(tiers(&out), [Tier::DenyallowBlock, Tier::DenyallowException, Tier::DenyallowException]);
    // A `$genericblock` exception there would lift the block on its page.
    let generic = NetworkRule { scope: ExceptionScope::GENERICBLOCK, ..exc("@@||sub.s.com^$genericblock") };
    let out_generic = run(&[rule.clone(), generic], V15).0;
    assert_eq!(tiers(&out_generic)[..3], [Tier::Block, Tier::Exception, Tier::Exception]);
    assert!(out
        .iter()
        .all(|t| t.rule.trigger.if_top_url == host_top_url("*s.com").map(|u| vec![u])));
}

#[test]
fn cname_exception_lifts_nothing() {
    let cname = NetworkRule {
        runtime_only_options: vec!["cname".into()],
        ..exc("@@||google.*^")
    };
    let (out, stats) = run(&[net("||mail-ads.google.com^"), cname], V15);
    assert_eq!(out.len(), 2);
    assert!(out.iter().all(|t| matches!(t.rule.action, crate::webkit::WkAction::Block)));
    assert_eq!(stats.dropped.get("dnr:cname-exception"), Some(&1));
}

#[test]
fn host_only_pattern_as_page_condition_for_document_exception() {
    let rule = NetworkRule {
        scope: ExceptionScope::DOC,
        ..exc("@@||example.org^$document")
    };
    check(
        std::slice::from_ref(&rule),
        V15,
        r#"[{"trigger":{"url-filter":".*","if-domain":["*example.org"]},"action":{"type":"ignore-previous-rules"}}]"#,
    );
    let out = run(std::slice::from_ref(&rule), V15).0;
    assert_eq!(tiers(&out), [Tier::DocumentException]);
}

#[test]
fn document_exception_without_pattern_matches_everything() {
    let rule = NetworkRule {
        scope: ExceptionScope::DOC,
        ..exc("@@$document")
    };
    check(
        std::slice::from_ref(&rule),
        V15,
        r#"[{"trigger":{"url-filter":".*"},"action":{"type":"ignore-previous-rules"}}]"#,
    );
}

#[test]
fn document_exception_with_path_uses_if_top_url() {
    let rule = NetworkRule {
        scope: ExceptionScope::DOC,
        ..exc("@@||example.org/news^$document")
    };
    check(
        std::slice::from_ref(&rule),
        V15,
        r#"[{"trigger":{"url-filter":".*","if-top-url":["^[a-z]+://([a-z0-9._-]+\\.)?example\\.org/news[^a-zA-Z0-9_.%-]","^[a-z]+://([a-z0-9._-]+\\.)?example\\.org/news$"]},"action":{"type":"ignore-previous-rules"}}]"#,
    );
}

#[test]
fn generichide_exception_uses_generic_hide_tier() {
    let rule = NetworkRule {
        scope: ExceptionScope::GHIDE,
        ..exc("@@||example.org^$generichide")
    };
    let out = check(
        std::slice::from_ref(&rule),
        V15,
        r#"[{"trigger":{"url-filter":".*","if-domain":["*example.org"]},"action":{"type":"ignore-previous-rules"}}]"#,
    );
    assert_eq!(tiers(&out), [Tier::GenericHideException]);
}

#[test]
fn elemhide_and_specifichide_use_elemhide_tier() {
    for scope in [ExceptionScope::EHIDE, ExceptionScope::SHIDE] {
        let rule = NetworkRule {
            scope,
            ..exc("@@||example.org^$elemhide")
        };
        let out = check(
            std::slice::from_ref(&rule),
            V15,
            r#"[{"trigger":{"url-filter":".*","if-domain":["*example.org"]},"action":{"type":"ignore-previous-rules"}}]"#,
        );
        assert_eq!(tiers(&out), [Tier::ElemHideException]);
    }
}

#[test]
fn page_exception_with_request_types_keeps_both_halves() {
    // EasyList ships `@@||jokerly.com/Okidak/vastChecker.htm$document,subdocument`.
    let rule = NetworkRule {
        scope: ExceptionScope::DOC,
        types: RT::DOC | RT::FRAME,
        ..exc("@@||jokerly.com/v.htm$document,subdocument")
    };
    let out = check(
        std::slice::from_ref(&rule),
        V15,
        r#"[{"trigger":{"url-filter":".*","if-top-url":["^[a-z]+://([a-z0-9._-]+\\.)?jokerly\\.com/v\\.htm"]},"action":{"type":"ignore-previous-rules"}},{"trigger":{"url-filter":"^[a-z]+://([a-z0-9._-]+\\.)?jokerly\\.com/v\\.htm","resource-type":["document"],"load-context":["child-frame"]},"action":{"type":"ignore-previous-rules"}}]"#,
    );
    assert_eq!(tiers(&out), [Tier::DocumentException, Tier::Exception]);
}

#[test]
fn page_exception_intersects_host_prefix_and_drops_excludes() {
    // uBO Quick Fixes ships `@@||shrink.$ghide,domain=shrink.icu|shrink.yt`.
    let prefix = NetworkRule {
        scope: ExceptionScope::GHIDE,
        from: list(&["shrink.icu", "other.com"], &["a.shrink.icu"]),
        ..exc("@@||shrink.$ghide")
    };
    let host = NetworkRule {
        scope: ExceptionScope::EHIDE,
        from: list(&[], &["y.com"]),
        ..exc("@@||x.com^$elemhide")
    };
    check(
        &[prefix, host],
        V15,
        r#"[{"trigger":{"url-filter":".*","if-domain":["*shrink.icu"]},"action":{"type":"ignore-previous-rules"}},{"trigger":{"url-filter":".*","if-domain":["*x.com"]},"action":{"type":"ignore-previous-rules"}}]"#,
    );
    // Either half alone would hand the exception to far more pages.
    let google = NetworkRule {
        scope: ExceptionScope::DOC,
        from: list(&["google.com"], &[]),
        ..exc("@@http://adsense.google.$document")
    };
    assert_eq!(drop_reason(&[google], V15), ["dnr:scope-domain-intersection"]);
}

#[test]
fn page_exception_with_regex_pattern_on_safari_14_widens() {
    let rule = NetworkRule {
        scope: ExceptionScope::GHIDE,
        ..exc("@@/news/$generichide")
    };
    check(
        std::slice::from_ref(&rule),
        V14,
        r#"[{"trigger":{"url-filter":".*"},"action":{"type":"ignore-previous-rules"}}]"#,
    );
}

#[test]
fn genericblock_is_one_ignore_between_generic_and_specific_blocks() {
    let genericblock = NetworkRule {
        scope: ExceptionScope::GENERICBLOCK,
        ..exc("@@||x.com^$genericblock")
    };
    let generic = NetworkRule { types: RT::SCRIPT, ..net("/ads.js") };
    let specific = NetworkRule { types: RT::SCRIPT, from: list(&["y.com"], &[]), ..net("/ads.js") };
    let (out, _) = run(&[generic, genericblock, specific], V15);
    // The generic block keeps no unless-domain: that copy on every generic
    // block crashed WebKit's compiler (Safari ContentBlockerLoader).
    assert_eq!(
        json(&out),
        as_written(r#"[{"trigger":{"url-filter":"/ads\\.js","resource-type":["script"]},"action":{"type":"block"}},{"trigger":{"url-filter":".*","resource-type":["image","style-sheet","script","font","raw","media"],"if-domain":["*x.com"]},"action":{"type":"ignore-previous-rules"}},{"trigger":{"url-filter":"/ads\\.js","resource-type":["script"],"if-domain":["*y.com"]},"action":{"type":"block"}}]"#, V15)
    );
    assert_eq!(tiers(&out), [Tier::GenericBlock, Tier::GenericBlockException, Tier::Block]);
    let scoped = NetworkRule {
        scope: ExceptionScope::GHIDE,
        ..net("||x.com^$generichide")
    };
    assert_eq!(
        drop_reason(std::slice::from_ref(&scoped), V15),
        ["dnr:scope-on-block"]
    );
}

/// uBO stores a filter per type and, for `*$domain=a|b`, per page
/// hostname; a badfilter removes the pieces it shares and no others.
#[test]
fn badfilter_cancels_the_types_and_origins_it_names() {
    let bad = |r: NetworkRule| NetworkRule { badfilter: true, ..r };
    let typed = |t| NetworkRule { types: t, ..net("||ads.com^") };
    let (out, _) = run(&[typed(RT::SCRIPT | RT::IMAGE), bad(typed(RT::SCRIPT))], V15);
    assert_eq!(json(&out), r#"[{"trigger":{"url-filter":"^[a-z]+://([a-z0-9._-]+\\.)?ads\\.com[/:?#]","resource-type":["image"]},"action":{"type":"block"}}]"#);
    let origin = |d: &[&str]| NetworkRule {
        types: RT::SCRIPT,
        party: Party::Third,
        from: list(d, &[]),
        ..net("*")
    };
    let (out, _) = run(&[origin(&["a.com", "b.com", "c.com"]), bad(origin(&["b.com"]))], V15);
    assert_eq!(json(&out), as_written(r#"[{"trigger":{"url-filter":".*","resource-type":["script"],"load-type":["third-party"],"if-domain":["*a.com","*c.com"]},"action":{"type":"block"}}]"#, V15));
    // A typeless badfilter cancels a typed filter's network types only.
    let (out, _) = run(&[typed(RT::all().difference(RT::POPUP | RT::POPUNDER)), bad(typed(RT::empty()))], V15);
    assert_eq!(json(&out), r#"[{"trigger":{"url-filter":"^[a-z]+://([a-z0-9._-]+\\.)?ads\\.com[/:?#]","resource-type":["document"],"load-context":["top-frame"]},"action":{"type":"block"}}]"#);
}

#[test]
fn badfilter_cancels_identical_filter_only() {
    let block = NetworkRule {
        types: RT::SCRIPT,
        ..net("||ads.com^")
    };
    let bad = NetworkRule {
        badfilter: true,
        types: RT::SCRIPT,
        ..net("||ads.com^")
    };
    let rules = [
        NetworkRule {
            types: RT::SCRIPT,
            ..net("||ads.com^")
        },
        bad.clone(),
        block,
    ];
    let (out, stats) = run(&rules, V15);
    assert!(out.is_empty());
    assert!(stats.dropped.is_empty());
    let other = NetworkRule {
        types: RT::IMAGE,
        ..net("||ads.com^")
    };
    let (out, _) = run(&[other, bad], V15);
    assert_eq!(out.len(), 1);
}

#[test]
fn badfilter_is_global_and_respects_exception_flag() {
    let bad = NetworkRule {
        badfilter: true,
        types: RT::SCRIPT,
        ..exc("@@||ads.com^")
    };
    let rules = [
        NetworkRule {
            types: RT::SCRIPT,
            ..net("||ads.com^")
        },
        NetworkRule {
            types: RT::SCRIPT,
            ..exc("@@||ads.com^")
        },
        bad,
    ];
    let (out, _) = run(&rules, V15);
    assert_eq!(out.len(), 1);
    assert_eq!(tiers(&out), [Tier::GenericBlock]);
}

#[test]
fn identical_rules_are_deduplicated() {
    let rule = NetworkRule {
        types: RT::SCRIPT,
        ..net("||x.com^")
    };
    let (out, _) = run(&[rule.clone(), rule], V15);
    assert_eq!(out.len(), 1);
}

#[test]
fn blocks_differing_only_in_if_domain_are_merged() {
    let a = NetworkRule {
        from: list(&["a.com"], &[]),
        types: RT::SCRIPT,
        ..net("||t.com^")
    };
    let b = NetworkRule {
        from: list(&["b.com"], &[]),
        types: RT::SCRIPT,
        ..net("||t.com^")
    };
    check(
        &[a, b],
        V15,
        r#"[{"trigger":{"url-filter":"^[a-z]+://([a-z0-9._-]+\\.)?t\\.com[/:?#]","resource-type":["script"],"if-domain":["*a.com","*b.com"]},"action":{"type":"block"}}]"#,
    );
}

#[test]
fn blocks_a_later_bare_host_block_covers_are_dropped() {
    let scoped = |s: &str| NetworkRule { from: list(&["a.com"], &[]), ..net(s) };
    let rules = [
        net("||ads.x.com^"),
        NetworkRule { types: RT::SCRIPT, ..net("||x.com/path") },
        NetworkRule { party: Party::Third, ..net("||cdn.x.com:8080/") },
        // An earlier tier than the bare block: a `$genericblock` sits between.
        scoped("||ads.x.com^"),
        // Not at a label of x.com, or not ending the host.
        net("||ads.xx.com^"),
        net("||ads.x.com.evil.net^"),
        net("||ads.x.com"),
        net("||x.com^"),
        net("||x.com^"),
        // An important bare block also covers scoped blocks.
        scoped("||ads.y.com^"),
        NetworkRule { important: true, ..net("||y.com^") },
        // Only a bare block covers.
        net("||ads.z.com^"),
        NetworkRule { party: Party::Third, ..net("||z.com^") },
    ];
    let (out, _) = run(&rules, V26);
    let kept: Vec<_> = out.iter().map(|t| (t.tier, t.rule.trigger.url_filter.replace("^[a-z]+://([a-z0-9._-]+\\.)?", ""))).collect();
    assert_eq!(
        kept,
        [
            (Tier::Block, r"ads\.x\.com[/:?#]".into()),
            (Tier::GenericBlock, r"ads\.xx\.com[/:?#]".into()),
            (Tier::GenericBlock, r"ads\.x\.com\.evil\.net[/:?#]".into()),
            (Tier::GenericBlock, r"ads\.x\.com".into()),
            (Tier::GenericBlock, r"x\.com[/:?#]".into()),
            (Tier::ImportantBlock, r"y\.com[/:?#]".into()),
            (Tier::GenericBlock, r"ads\.z\.com[/:?#]".into()),
            (Tier::GenericBlock, r"z\.com[/:?#]".into()),
        ]
    );
    // Bare untyped ||x.com^ must never subsume explicit ||x.com^$document.
    let doc_and_bare = [
        NetworkRule { types: RT::DOC, ..net("||x.com^") },
        net("||x.com^"),
    ];
    let (doc_out, _) = run(&doc_and_bare, V26);
    assert_eq!(doc_out.len(), 2, "bare untyped host must not drop $document rule");
}

#[test]
fn merge_keeps_tiers_apart() {
    let block = NetworkRule {
        from: list(&["a.com"], &[]),
        types: RT::SCRIPT,
        ..net("||t.com^")
    };
    let except = NetworkRule {
        from: list(&["b.com"], &[]),
        types: RT::SCRIPT,
        ..exc("@@||t.com^")
    };
    let (out, _) = run(&[block, except], V15);
    assert_eq!(tiers(&out), [Tier::Block, Tier::Exception]);
}

#[test]
fn unsupported_action_and_no_types_on_block_report_reasons() {
    assert_eq!(
        drop_reason(
            &[NetworkRule {
                types: RT::WEBRTC,
                ..net("||x.com^")
            }],
            V15
        ),
        ["dnr:type"]
    );
    assert_eq!(
        drop_reason(
            &[NetworkRule {
                types: RT::FRAME,
                ..net("||x.com^")
            }],
            V13
        ),
        ["dnr:document-needs-safari-15"]
    );
}

#[test]
fn match_all_pattern_with_no_conditions_is_every_request() {
    check(
        &[NetworkRule {
            types: RT::IMAGE,
            ..net("*")
        }],
        V15,
        r#"[{"trigger":{"url-filter":".*","resource-type":["image"]},"action":{"type":"block"}}]"#,
    );
}

#[test]
fn left_anchor_and_right_anchor_patterns() {
    check(
        &[NetworkRule {
            types: RT::IMAGE,
            ..net("|https://cdn.com/a.gif|")
        }],
        V15,
        r#"[{"trigger":{"url-filter":"^https://cdn\\.com/a\\.gif$","resource-type":["image"]},"action":{"type":"block"}}]"#,
    );
}

#[test]
fn separator_and_wildcard_patterns() {
    check(
        &[NetworkRule {
            types: RT::IMAGE,
            ..net("banner^*.gif")
        }],
        V15,
        r#"[{"trigger":{"url-filter":"banner[^a-zA-Z0-9_.%-].*\\.gif","resource-type":["image"]},"action":{"type":"block"}}]"#,
    );
}

#[test]
fn untranslatable_regex_drops_block_and_widens_exception() {
    let block = NetworkRule {
        types: RT::SCRIPT,
        ..net("/(?=a)b/")
    };
    assert_eq!(
        drop_reason(std::slice::from_ref(&block), V15),
        ["dnr:url-filter"]
    );
    let except = NetworkRule {
        types: RT::SCRIPT,
        ..exc("@@/(?=a)b/")
    };
    check(
        std::slice::from_ref(&except),
        V15,
        r#"[{"trigger":{"url-filter":".*","resource-type":["script"]},"action":{"type":"ignore-previous-rules"}}]"#,
    );
}

#[test]
fn regex_pattern_translates_digit_class() {
    // The class gets the filter its own WebKit NFA (`regex::apart`).
    check(
        &[NetworkRule {
            types: RT::SCRIPT,
            ..net("/ads\\d{2}\\.js/")
        }],
        V15,
        r#"[{"trigger":{"url-filter":"a*ads[0-9][0-9]\\.js","resource-type":["script"]},"action":{"type":"block"}}]"#,
    );
}

#[test]
fn tiers_follow_block_important_and_exception_order() {
    let rules = [
        net("||x.com/a"),
        NetworkRule {
            important: true,
            ..net("||y.com/a")
        },
        exc("@@||x.com/ok"),
    ];
    let (out, _) = run(&rules, V15);
    assert_eq!(
        tiers(&out),
        [
            Tier::GenericBlock,
            Tier::GenericBlock,
            Tier::ImportantBlock,
            Tier::ImportantBlock,
            Tier::Exception,
            Tier::Exception
        ]
    );
}

#[test]
fn same_rule_on_safari_26_matches_15() {
    let rule = NetworkRule {
        types: RT::SCRIPT,
        ..net("||x.com^")
    };
    let (a, _) = run(std::slice::from_ref(&rule), V15);
    let (b, _) = run(std::slice::from_ref(&rule), V26);
    assert_eq!(json(&a), json(&b));
}

#[test]
fn entity_exclude_on_block_uses_unless_top_url() {
    let rule = NetworkRule {
        from: DomainList {
            include: vec![],
            exclude: vec![DomainMatcher::Entity("google".into())],
        },
        types: RT::SCRIPT,
        ..net("||t.com^")
    };
    check(
        std::slice::from_ref(&rule),
        V15,
        r#"[{"trigger":{"url-filter":"^[a-z]+://([a-z0-9._-]+\\.)?t\\.com[/:?#]","resource-type":["script"],"unless-top-url":["^[a-z]+://([a-z0-9._-]+\\.)?google\\.(com?\\.)?[^:/.]+[/:?#]"]},"action":{"type":"block"}}]"#,
    );
}

fn mixed_exclude(types: RT, exception: bool) -> NetworkRule {
    let rule = NetworkRule {
        from: DomainList {
            include: vec![],
            exclude: vec![DomainMatcher::Hostname("a.com".into()), DomainMatcher::Entity("google".into())],
        },
        types,
        ..net("||t.com^")
    };
    NetworkRule { exception, ..rule }
}

/// A hostname and an entity exclusion together are one `unless-top-url`,
/// so the block is kept, and an exception keeps both of them.
#[test]
fn mixed_exclude_on_block_uses_one_unless_top_url() {
    check(
        &[mixed_exclude(RT::SCRIPT, false)],
        V15,
        r#"[{"trigger":{"url-filter":"^[a-z]+://([a-z0-9._-]+\\.)?t\\.com[/:?#]","resource-type":["script"],"unless-top-url":["^[a-z]+://([a-z0-9._-]+\\.)?a\\.com[/:?#]","^[a-z]+://([a-z0-9._-]+\\.)?google\\.(com?\\.)?[^:/.]+[/:?#]"]},"action":{"type":"block"}}]"#,
    );
    let (out, _) = run(&[mixed_exclude(RT::SCRIPT, true)], V15);
    let text = json(&out);
    assert!(text.contains(r#""unless-top-url":["^[a-z]+://([a-z0-9._-]+\\.)?a\\.com[/:?#]","^[a-z]+://([a-z0-9._-]+\\.)?google"#), "{text}");
}

/// Below Safari 15 a block with both kinds stays dropped, and so does one
/// whose hostname is not ASCII.
#[test]
fn mixed_exclude_needs_safari_15_and_ascii_hosts() {
    assert_eq!(drop_reason(&[mixed_exclude(RT::SCRIPT, false)], V14), ["dnr:domain"]);
    let idn = NetworkRule {
        from: DomainList {
            include: vec![],
            exclude: vec![DomainMatcher::Hostname("bücher.de".into()), DomainMatcher::Entity("google".into())],
        },
        types: RT::SCRIPT,
        ..net("||t.com^")
    };
    assert_eq!(drop_reason(&[idn], V15), ["dnr:domain"]);
}

#[test]
fn exception_with_left_anchor_and_match_case() {
    let rule = NetworkRule {
        match_case: true,
        types: RT::IMAGE,
        ..exc("@@|https://cdn.net/ok.gif")
    };
    check(
        std::slice::from_ref(&rule),
        V15,
        r#"[{"trigger":{"url-filter":"^https://cdn\\.net/ok\\.gif","url-filter-is-case-sensitive":true,"resource-type":["image"]},"action":{"type":"ignore-previous-rules"}}]"#,
    );
}

#[test]
fn exception_to_redirect_is_ignore_previous() {
    let rule = NetworkRule {
        action: NetworkAction::Redirect {
            resource: "noop.js".into(),
            rule_only: false,
        },
        types: RT::SCRIPT,
        ..exc("@@||x.com^")
    };
    check(
        std::slice::from_ref(&rule),
        V15,
        r#"[{"trigger":{"url-filter":"^[a-z]+://([a-z0-9._-]+\\.)?x\\.com[/:?#]","resource-type":["script"]},"action":{"type":"ignore-previous-rules"}}]"#,
    );
}

#[test]
fn exception_with_denyallow_drops_only_the_option() {
    let rule = NetworkRule {
        denyallow: vec!["cdn.com".into()],
        types: RT::IMAGE,
        ..exc("@@||x.com^")
    };
    check(
        std::slice::from_ref(&rule),
        V15,
        r#"[{"trigger":{"url-filter":"^[a-z]+://([a-z0-9._-]+\\.)?x\\.com[/:?#]","resource-type":["image"]},"action":{"type":"ignore-previous-rules"}}]"#,
    );
}

#[test]
fn exception_to_a_block_domain_with_exclude_widens_to_include() {
    let rule = NetworkRule {
        from: list(&["a.com"], &["b.a.com"]),
        types: RT::IMAGE,
        ..exc("@@||x.com^")
    };
    check(
        std::slice::from_ref(&rule),
        V15,
        r#"[{"trigger":{"url-filter":"^[a-z]+://([a-z0-9._-]+\\.)?x\\.com[/:?#]","resource-type":["image"],"if-domain":["*a.com"]},"action":{"type":"ignore-previous-rules"}}]"#,
    );
}

#[test]
fn subdocument_exception_on_safari_14_is_a_no_op() {
    let rule = NetworkRule {
        types: RT::FRAME,
        ..exc("@@||x.com^")
    };
    let (out, stats) = run(std::slice::from_ref(&rule), V14);
    assert!(out.is_empty());
    assert!(stats.dropped.is_empty());
}

#[test]
fn ping_default_block_on_safari_13_skips_ping() {
    let rule = NetworkRule {
        types: RT::PING | RT::IMAGE,
        ..net("||x.com^")
    };
    check(
        std::slice::from_ref(&rule),
        V13,
        r#"[{"trigger":{"url-filter":"^[a-z]+://([a-z0-9._-]+\\.)?x\\.com[/:?#]","resource-type":["image"]},"action":{"type":"block"}}]"#,
    );
}

#[test]
fn important_exception_ordering_against_block() {
    let rules = [
        NetworkRule {
            types: RT::SCRIPT,
            ..net("||x.com^")
        },
        NetworkRule {
            types: RT::SCRIPT,
            ..exc("@@||x.com/ok")
        },
        NetworkRule {
            types: RT::SCRIPT,
            important: true,
            ..net("||x.com/bad")
        },
    ];
    let out = check(
        &rules,
        V15,
        r#"[{"trigger":{"url-filter":"^[a-z]+://([a-z0-9._-]+\\.)?x\\.com[/:?#]","resource-type":["script"]},"action":{"type":"block"}},{"trigger":{"url-filter":"^[a-z]+://([a-z0-9._-]+\\.)?x\\.com/ok","resource-type":["script"]},"action":{"type":"ignore-previous-rules"}},{"trigger":{"url-filter":"^[a-z]+://([a-z0-9._-]+\\.)?x\\.com/bad","resource-type":["script"]},"action":{"type":"block"}}]"#,
    );
    assert_eq!(
        tiers(&out),
        [Tier::GenericBlock, Tier::Exception, Tier::ImportantBlock]
    );
}

#[test]
fn document_block_on_safari_14_is_dropped() {
    let rule = NetworkRule {
        types: RT::DOC,
        ..net("||x.com^")
    };
    assert_eq!(
        drop_reason(std::slice::from_ref(&rule), V14),
        ["dnr:document-needs-safari-15"]
    );
}

#[test]
fn third_party_exception_keeps_load_type() {
    let rule = NetworkRule {
        party: Party::Third,
        types: RT::IMAGE,
        ..exc("@@||x.com^")
    };
    check(
        std::slice::from_ref(&rule),
        V15,
        r#"[{"trigger":{"url-filter":"^[a-z]+://([a-z0-9._-]+\\.)?x\\.com[/:?#]","resource-type":["image"],"load-type":["third-party"]},"action":{"type":"ignore-previous-rules"}}]"#,
    );
}

#[test]
fn exception_with_negated_type_drops_it_from_default() {
    let rule = NetworkRule {
        negated_types: RT::FRAME | RT::XHR,
        ..exc("@@||x.com^")
    };
    check(
        std::slice::from_ref(&rule),
        V15,
        r#"[{"trigger":{"url-filter":"^[a-z]+://([a-z0-9._-]+\\.)?x\\.com[/:?#]","resource-type":["image","style-sheet","script","font","media","ping","websocket","other"]},"action":{"type":"ignore-previous-rules"}}]"#,
    );
}

#[test]
fn all_types_exception_keeps_documents_in_one_trigger() {
    let rule = NetworkRule {
        types: RT::all(),
        ..exc("@@||x.com^")
    };
    check(
        std::slice::from_ref(&rule),
        V15,
        r#"[{"trigger":{"url-filter":"^[a-z]+://([a-z0-9._-]+\\.)?x\\.com[/:?#]","resource-type":["document","image","style-sheet","script","font","raw","media"]},"action":{"type":"ignore-previous-rules"}}]"#,
    );
}

#[test]
fn document_exception_with_domain_list_uses_if_domain() {
    let rule = NetworkRule {
        scope: ExceptionScope::DOC,
        from: list(&["news.com"], &[]),
        ..exc("@@$document")
    };
    check(
        std::slice::from_ref(&rule),
        V15,
        r#"[{"trigger":{"url-filter":".*","if-domain":["*news.com"]},"action":{"type":"ignore-previous-rules"}}]"#,
    );
}

#[test]
fn document_exception_intersects_pattern_and_from_domains() {
    let rule = NetworkRule {
        scope: ExceptionScope::DOC,
        from: list(&["shop.example.com"], &[]),
        ..exc("@@||example.com^$document")
    };
    let (out, _) = run(&[rule], V15);
    assert_eq!(
        out[0].rule.trigger.if_top_url,
        host_top_url("*shop.example.com").map(|u| vec![u])
    );
}

#[test]
fn generichide_exception_with_entity_uses_if_top_url() {
    let rule = NetworkRule {
        scope: ExceptionScope::GHIDE,
        from: DomainList {
            include: vec![DomainMatcher::Entity("google".into())],
            exclude: vec![],
        },
        ..exc("@@$generichide")
    };
    check(
        std::slice::from_ref(&rule),
        V15,
        r#"[{"trigger":{"url-filter":".*","if-top-url":["^[a-z]+://([a-z0-9._-]+\\.)?google\\.(com?\\.)?[^:/.]+[/:?#]"]},"action":{"type":"ignore-previous-rules"}}]"#,
    );
}

#[test]
fn badfilter_leaves_unrelated_exception_in_place() {
    let rules = [
        NetworkRule {
            types: RT::SCRIPT,
            ..exc("@@||x.com^")
        },
        NetworkRule {
            types: RT::SCRIPT,
            badfilter: true,
            ..net("||x.com^")
        },
    ];
    check(
        &rules,
        V15,
        r#"[{"trigger":{"url-filter":"^[a-z]+://([a-z0-9._-]+\\.)?x\\.com[/:?#]","resource-type":["script"]},"action":{"type":"ignore-previous-rules"}}]"#,
    );
}

/// Shapes covering every url-filter, top-url and domain form the compiler
/// emits, in both block and exception forms.
fn corpus() -> Vec<NetworkRule> {
    let patterns = [
        "||ads.com^",
        "||ads.com/x^*.js|",
        "|https://cdn.net/a.gif",
        "/banner\\d{2,4}\\.js/",
        "/^(?:ab|cd)$/",
        "ads^",
        "*",
        "||xn--bcher-kva.example^",
        "/a{3}[\\w.-]+(\\/x)?$/",
        "/(?=a)b/",
    ];
    let types = [
        RT::empty(),
        RT::SCRIPT,
        RT::DOC,
        RT::FRAME,
        RT::POPUP,
        RT::IMAGE
            | RT::CSS
            | RT::FONT
            | RT::MEDIA
            | RT::PING
            | RT::XHR
            | RT::OTHER
            | RT::OBJECT
            | RT::WEBSOCKET,
        RT::all(),
    ];
    let domains = [
        DomainList::default(),
        list(&["a.com", "b.org"], &[]),
        list(&[], &["a.com"]),
        list(&["a.com"], &["b.a.com"]),
        DomainList {
            include: vec![DomainMatcher::Entity("google".into())],
            exclude: vec![],
        },
        DomainList {
            include: vec![DomainMatcher::Regex("^ads\\d+".into())],
            exclude: vec![],
        },
        DomainList {
            include: vec![],
            exclude: vec![
                DomainMatcher::Entity("google".into()),
                DomainMatcher::Regex("cdn$".into()),
            ],
        },
        DomainList {
            include: vec![
                DomainMatcher::Hostname("a.com".into()),
                DomainMatcher::Entity("google".into()),
            ],
            exclude: vec![],
        },
    ];
    let mut out = Vec::new();
    for p in patterns {
        for t in &types {
            for d in &domains {
                for party in [Party::Any, Party::First, Party::Third, Party::StrictFirst] {
                    for exception in [false, true] {
                        for match_case in [false, true] {
                            out.push(NetworkRule {
                                exception,
                                match_case,
                                party,
                                types: *t,
                                from: d.clone(),
                                ..net(p)
                            });
                        }
                    }
                }
                for scope in [
                    ExceptionScope::DOC,
                    ExceptionScope::GHIDE,
                    ExceptionScope::EHIDE,
                    ExceptionScope::SHIDE,
                ] {
                    out.push(NetworkRule {
                        exception: true,
                        scope,
                        from: d.clone(),
                        ..net(p)
                    });
                }
            }
        }
    }
    out.push(NetworkRule {
        to: list(&["tracker.com"], &[]),
        ..net("*")
    });
    out.push(NetworkRule {
        to: list(&["tracker.com", "t2.net"], &[]),
        types: RT::SCRIPT,
        ..net("*")
    });
    out
}

/// Every trigger the corpus produces at every Safari version we gate on is
/// accepted by the real WebKit compiler (`/tmp/research/bench/wk`). Skipped
/// when the binary is missing.
#[test]
fn webkit_accepts_every_generated_trigger() {
    const WK: &str = "/tmp/research/bench/wk";
    if !std::path::Path::new(WK).exists() {
        eprintln!("skipping: {WK} not found");
        return;
    }
    let mut seen = std::collections::BTreeSet::new();
    for rule in corpus() {
        for v in [V13, V14, V15, V26] {
            for t in run(std::slice::from_ref(&rule), v).0 {
                seen.insert(to_json(std::slice::from_ref(&t.rule)));
            }
        }
    }
    let body = format!(
        "[{}]",
        seen.iter()
            .map(|r| &r[1..r.len() - 1])
            .collect::<Vec<_>>()
            .join(",")
    );
    let path = std::env::temp_dir().join(format!("wbe-network-wk-{}.json", std::process::id()));
    std::fs::write(&path, body).expect("write rules");
    let output = std::process::Command::new(WK)
        .arg(&path)
        .output()
        .expect("run wk");
    std::fs::remove_file(&path).ok();
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        stdout.trim_end().ends_with(" ok"),
        "{} distinct rules: {stdout}",
        seen.len()
    );
}

#[cfg(not(debug_assertions))]
#[test]
fn seventy_five_thousand_rules_compile_quickly() {
    let rules: Vec<NetworkRule> = (0..75_000u32)
        .map(|i| {
            let host = format!("h{}.example", i % 30_000);
            NetworkRule {
                types: if i % 3 == 0 { RT::SCRIPT } else { RT::empty() },
                from: if i % 5 == 0 {
                    list(&["site.com"], &[])
                } else {
                    DomainList::default()
                },
                exception: i % 11 == 0,
                ..net(&format!("||{host}^"))
            }
        })
        .collect();
    let start = std::time::Instant::now();
    let (out, _) = run(&rules, V15);
    let elapsed = start.elapsed();
    assert!(!out.is_empty());
    assert!(elapsed.as_millis() < 100, "75k rules took {elapsed:?}");
}
#[test]
fn adguard_important_exceptions_follow_important_blocks() {
    let text = "||ads.example^$important\n@@||ads.example^$important";
    let output = crate::compile(&[crate::ListInput { text, trusted: false }], &crate::CompileOptions { safari: SafariVersion::new(18, 0) });
    assert!(output.stats.dropped.is_empty(), "{:?}", output.stats.dropped);
    let rules: serde_json::Value = serde_json::from_str(&crate::webkit::to_json(&output.webkit)).unwrap();
    let arr = rules.as_array().unwrap();
    assert_eq!(arr.len(), 4);
    assert_eq!(arr[0]["action"]["type"], "block");
    assert_eq!(arr[1]["action"]["type"], "block");
    assert_eq!(arr[2]["action"]["type"], "ignore-previous-rules");
    assert_eq!(arr[3]["action"]["type"], "ignore-previous-rules");
}

#[test]
fn negative_lookahead_regex_splits_into_block_and_exception() {
    let text = "/^https:\\/\\/nstatic\\.dcinside\\.com\\/dc\\/event\\/nft_gaejugi\\/(?!nftcon)/$domain=dcinside.com";
    let output = crate::compile(
        &[crate::ListInput { text, trusted: false }],
        &crate::CompileOptions { safari: SafariVersion::new(18, 0) },
    );
    assert!(output.stats.dropped.is_empty(), "{:?}", output.stats.dropped);
    let rules: serde_json::Value = serde_json::from_str(&crate::webkit::to_json(&output.webkit)).unwrap();
    let arr = rules.as_array().unwrap();
    // Untyped rules emit two type triggers (subresources + child-frame document) per side.
    assert_eq!(arr.len(), 4);
    assert!(arr[0..2].iter().all(|r| r["action"]["type"] == "block"));
    assert!(arr[2..4].iter().all(|r| r["action"]["type"] == "ignore-previous-rules"));
    let block_re = ::regex::RegexBuilder::new(arr[0]["trigger"]["url-filter"].as_str().unwrap())
        .case_insensitive(true).build().unwrap();
    let allow_re = ::regex::RegexBuilder::new(arr[2]["trigger"]["url-filter"].as_str().unwrap())
        .case_insensitive(true).build().unwrap();
    let blocked = "https://nstatic.dcinside.com/dc/event/nft_gaejugi/puppy.png";
    let allowed = "https://nstatic.dcinside.com/dc/event/nft_gaejugi/nftcon_01.png";
    assert!(block_re.is_match(blocked) && !allow_re.is_match(blocked));
    assert!(block_re.is_match(allowed) && allow_re.is_match(allowed));
}

#[test]
fn negative_lookahead_with_alternation_and_suffix() {
    let text = concat!(
        "/^https?:\\/\\/www\\.tinnews\\.co\\.kr\\/data\\/tinnews_co_kr\\/banner\\/(?!(favicon\\.ico|2020040642392902))/$domain=tinnews.co.kr\n",
        "/^https:\\/\\/image\\.aladin\\.co\\.kr\\/img\\/banner\\/flash\\/welcome\\/nav\\/(?!181010)[0-9]+_tab/$domain=aladin.co.kr\n",
        "/^https:\\/\\/bad\\.example\\/(?!a(?=b))/$domain=bad.example\n"
    );
    let output = crate::compile(
        &[crate::ListInput { text, trusted: false }],
        &crate::CompileOptions { safari: SafariVersion::new(18, 0) },
    );
    // First two compile; nested positive lookahead inside negative lookahead is dropped cleanly.
    assert_eq!(output.stats.dropped.get("dnr:url-filter").copied(), Some(1));
    let rules: serde_json::Value = serde_json::from_str(&crate::webkit::to_json(&output.webkit)).unwrap();
    let arr = rules.as_array().unwrap();
    // tinnews: 1 block + 2 allows; aladin: 1 block + 1 allow; x2 type triggers each = 10.
    assert_eq!(arr.len(), 10);
    assert_eq!(arr.iter().filter(|r| r["action"]["type"] == "block").count(), 4);
    assert_eq!(arr.iter().filter(|r| r["action"]["type"] == "ignore-previous-rules").count(), 6);
    assert!(arr.iter().all(|r| r["trigger"]["url-filter"].as_str().unwrap() != ".*"));
}

#[test]
fn uritransform_directives_and_doc_exceptions_stay_out_of_content_blocker() {
    let text = concat!(
        "/^https:\\/\\/(?:www\\.)?instagram\\.com\\/(.*)/$doc,uritransform=//https:\\/\\/kittygr.am\\/$1/\n",
        "@@/^https:\\/\\/(?:www\\.)?instagram\\.com\\/specificpath/$doc,uritransform\n",
        "@@/^https:\\/\\/(?:www\\.)?instagram\\.com\\/other/$doc,uritransform=//https:\\/\\/kittygr.am\\/$1/\n"
    );
    let output = crate::compile(
        &[crate::ListInput { text, trusted: false }],
        &crate::CompileOptions { safari: SafariVersion::new(18, 0) },
    );
    // Handled by Safari DNR rather than native content blockers; crucially,
    // `@@...$doc,uritransform` must never emit a page-wide ignore-previous-rules.
    assert_eq!(output.stats.dropped.get("dnr:uritransform").copied(), Some(3));
    let rules: serde_json::Value = serde_json::from_str(&crate::webkit::to_json(&output.webkit)).unwrap();
    assert_eq!(rules.as_array().unwrap().len(), 0);
}
