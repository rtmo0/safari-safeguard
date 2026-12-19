use super::*;
use serde_json::{json, Value};
use std::collections::HashSet;

/// The rules blocker `target` keeps from `list`, site scope applied.
fn included(plan: &Plan, target: usize, list: usize) -> Vec<Rule> {
    let scope = &plan.lists[list].scope;
    let mut out = Vec::new();
    for p in plan.parsed[list].records() {
        if plan.keeps(target, list, p) {
            scoped(plan.rule(list, p), scope, &mut out);
        }
    }
    out
}

fn plan(lists: Value, targets: Value, cosmetics: Value) -> Plan {
    Plan::new(serde_json::from_value(json!({"safari": [18, 0], "lists": lists, "targets": targets, "cosmetics": cosmetics})).unwrap())
}

/// `plan`, for blockers Safari would limit to `rules` rules each.
fn plan_within(rules: usize, lists: Value, targets: Value) -> Plan {
    let limits = json!({"rules": rules});
    Plan::new(serde_json::from_value(json!({"safari": [18, 0], "lists": lists, "targets": targets, "limits": limits})).unwrap())
}

fn rules(plan: &Plan, target: usize) -> Vec<Value> {
    serde_json::from_str(&crate::webkit::to_json(
        &plan.compile_target(target, &[]).output.webkit,
    ))
    .unwrap()
}

fn two_lists(left: &str, right: &str) -> Plan {
    plan(
        json!([{ "id":"left", "text":left }, { "id":"right", "text":right }]),
        json!([{ "slot":1, "lists":[{"list":0}] }, { "slot":2, "lists":[{"list":1}] }]),
        json!({}),
    )
}

fn two_list_request(left: &str, right: &str, scope: Value) -> PlanRequest {
    serde_json::from_value(json!({
        "safari": [18, 0],
        "lists": [{ "id": "left", "text": left, "scope": scope }, { "id": "right", "text": right }],
        "targets": [{ "slot": 1, "lists": [{"list": 0}, {"list": 1}] }],
    }))
    .unwrap()
}

#[test]
fn parse_cache_reparses_only_changed_lists() {
    let cache = ParseCache::default();
    let first = Plan::with_cache(two_list_request("||a.example^", "||b.example^", json!({})), &cache);
    let changed = "||c.example^\n||d.example^";
    let second = Plan::with_cache(two_list_request("||a.example^", changed, json!({})), &cache);
    assert!(Arc::ptr_eq(&first.parsed[0], &second.parsed[0]));
    assert!(!Arc::ptr_eq(&first.parsed[1], &second.parsed[1]));
    // The new entry replaces the old one: the cache holds one plan's lists.
    assert_eq!(cache.entries().len(), 2);
    let fresh = Plan::new(two_list_request("||a.example^", changed, json!({})));
    assert_eq!(rules(&second, 0), rules(&fresh, 0));
    // A site scope changes what the records hold, so it is part of the key.
    let scoped = Plan::with_cache(
        two_list_request("||a.example^", changed, json!({"exclude": ["a.example"]})),
        &cache,
    );
    assert!(!Arc::ptr_eq(&second.parsed[0], &scoped.parsed[0]));
    cache.clear();
    assert!(cache.entries().is_empty());
}

#[test]
fn file_list_is_not_read_again_once_its_key_is_cached() {
    let path = std::env::temp_dir().join(format!("wbe-apply-key-{}", std::process::id()));
    std::fs::write(&path, "||one.example^\n").unwrap();
    let file = path.to_str().unwrap().to_owned();
    let request = |key: Option<&str>| -> PlanRequest {
        serde_json::from_value(json!({
            "safari": [18, 0],
            "lists": [{"id": "list", "path": file, "cache_key": key}],
            "targets": [{"slot": 1, "lists": [{"list": 0}]}]
        }))
        .unwrap()
    };
    let cache = ParseCache::default();
    let first = Plan::try_with_cache(request(Some("key")), &cache).unwrap();
    std::fs::remove_file(&path).unwrap();
    // The file is gone, yet its key still finds the parse: nothing was read.
    let second = Plan::try_with_cache(request(Some("key")), &cache).unwrap();
    assert!(Arc::ptr_eq(&first.parsed[0], &second.parsed[0]));
    assert_eq!(rules(&first, 0), rules(&second, 0));
    assert!(Plan::try_with_cache(request(None), &cache).is_err());
}

#[test]
fn list_file_with_invalid_utf8_still_plans() {
    let path = std::env::temp_dir().join(format!("wbe-apply-utf8-{}", std::process::id()));
    std::fs::write(&path, b"||one.example^\n# \xff\n||two.example^\n").unwrap();
    let file = path.to_str().unwrap().to_owned();
    let request: PlanRequest = serde_json::from_value(json!({
        "safari": [18, 0],
        "lists": [{"id": "list", "path": file}],
        "targets": [{"slot": 1, "lists": [{"list": 0}]}]
    }))
    .unwrap();
    let plan = Plan::try_new(request);
    std::fs::remove_file(&path).unwrap();
    assert_eq!(rules(&plan.unwrap(), 0).len(), 4);
}

#[test]
fn packing_decision_follows_the_extras_it_measures() {
    let request = |extras: Value| -> PlanRequest {
        serde_json::from_value(json!({
            "safari": [18, 0], "limits": {"rules": 1},
            "lists": [{"id": "list", "text": "||one.example^$script"}],
            "targets": [{"slot": 1, "lists": [{"list": 0}]}, {"slot": 2, "lists": []}],
            "extras": extras
        }))
        .unwrap()
    };
    let extra = json!([{"text": "||two.example^$script"}]);
    assert!(Plan::new(request(json!([]))).capacity().is_none());
    // The same lists with the extra measure over the limit. The packing kept
    // for the first plan must not answer for this one.
    assert!(Plan::new(request(extra)).capacity().is_some());
    assert!(Plan::new(request(json!([]))).capacity().is_none());
}

#[test]
fn chunked_parse_matches_one_piece() {
    let text: String = (0..300)
        .map(|i| match i % 4 {
            _ if i % 50 == 7 => format!("!#safari_cb_affinity{}\n", ["(privacy)", "", "(general,social)"][i % 3]),
            0 => format!("||ad{i}.example^$third-party\n"),
            1 => format!("! comment {i}\n"),
            2 => format!("@@||ad{}.example^\r\n", i - 2),
            _ => format!("example.com##.ad-{i}\n"),
        })
        .collect();
    let list = ListSpec {
        id: "chunks".into(),
        text,
        path: None,
        cache_key: None,
        trusted: false,
        scope: SiteScope::default(),
        blocks: true,
    };
    let records = |parsed: &ParsedList| -> Vec<(usize, u32, u64, bool, bool, Option<u8>)> {
        parsed
            .records()
            .map(|p| (p.offset, p.line, p.identity, p.shared, p.network, p.affinity))
            .collect()
    };
    let whole = parse_chunked(&list, &list.text, usize::MAX);
    for chunk in [1, 64, 1000] {
        let chunked = parse_chunked(&list, &list.text, chunk);
        assert!(chunked.chunks.len() > 1, "chunk {chunk} gives one chunk");
        assert_eq!(records(&chunked), records(&whole), "chunk {chunk}");
        assert_eq!(chunked.has_affinity, whole.has_affinity);
        assert_eq!(chunked.stats.lines, whole.stats.lines);
        assert_eq!(chunked.stats.rules, whole.stats.rules);
    }
}

#[test]
fn untyped_host_blocks_allow_top_level_navigation_while_explicit_document_blocks() {
    let plan = plan(
        json!([{
            "id": "list",
            "text": "||bn5x.net^\n0.0.0.0 hosts.example\n||Mixed.Example^\n||phish.example^$document\n||scam.example^$all\n"
        }]),
        json!([{ "slot": 1, "lists": [{ "list": 0 }] }]),
        json!({}),
    );
    for url in ["https://disneyplus.bn5x.net/c/123?u=https://disneyplus.com/", "https://hosts.example/", "https://mixed.example/"] {
        assert!(!verdict(&plan, url, url, "document", false).blocked, "top-level nav should pass: {url}");
        assert!(verdict(&plan, url, "https://filmarks.com/", "script", false).blocked, "subresource should block: {url}");
    }
    for url in ["https://phish.example/", "https://scam.example/"] {
        assert!(verdict(&plan, url, url, "document", false).blocked, "explicit $document/$all must block: {url}");
    }
}

#[test]
fn cross_blocker_cosmetic_exception() {
    let plan = two_lists("##.consent-dialog", "example.com#@#.consent-dialog");
    let output = rules(&plan, 0);
    assert!(
        output.iter().any(|r| r["trigger"]["unless-domain"]
            .to_string()
            .contains("example.com")),
        "{output:?}"
    );
}

#[test]
fn cross_blocker_wildcard_exception() {
    let plan = two_lists("||cdn.example^", "@@*$script,domain=example.com");
    assert!(rules(&plan, 0)
        .iter()
        .any(|r| r["action"]["type"] == "ignore-previous-rules"));
}

#[test]
fn cross_blocker_badfilter() {
    let plan = two_lists("||cdn.example^", "||cdn.example^$badfilter");
    assert!(rules(&plan, 0).is_empty());
}

#[test]
fn excluded_segment_respects_badfilter() {
    let plan = plan(
        json!([{ "id":"list", "text":"||cdn.example^\n||cdn.example^$badfilter", "scope":{"exclude":["other.com"]} }]),
        json!([{ "slot":1, "lists":[{"list":0}] }]),
        json!({}),
    );
    assert!(!rules(&plan, 0)
        .iter()
        .any(|r| r["action"]["type"] == "block"));
}

#[test]
fn badfilter_cancels_across_site_scopes() {
    // uBO's own filters `$badfilter` rules of other lists; a site scope on
    // either list must not keep the filter alive.
    let scopes = [json!({}), json!({"exclude":["other.com"]}), json!({"only":["news.com"]})];
    for block_scope in &scopes {
        for bad_scope in &scopes {
            for targets in [json!([{"slot":1,"lists":[{"list":0},{"list":1}]}]),
                            json!([{"slot":1,"lists":[{"list":0}]}, {"slot":2,"lists":[{"list":1}]}])] {
                let plan = plan(
                    json!([{"id":"a", "text":"||cdn.example^\n||keep.example^", "scope":block_scope},
                           {"id":"b", "text":"||cdn.example^$badfilter", "scope":bad_scope}]),
                    targets,
                    json!({}),
                );
                let rules = rules(&plan, 0);
                assert!(!rules.iter().any(|r| r["trigger"]["url-filter"].as_str().unwrap().contains("cdn")),
                    "{block_scope} {bad_scope}: {rules:?}");
            }
        }
    }
}

#[test]
fn fingerprint_follows_only_what_a_blocker_compiles() {
    let make = |a: &str, b: &str| {
        plan(
            json!([{"id":"a", "text":a}, {"id":"b", "text":b}]),
            json!([{"slot":1,"lists":[{"list":0}]}, {"slot":2,"lists":[{"list":1}]}]),
            json!({}),
        )
    };
    let base = make("##.a", "##.b");
    let fp = |p: &Plan, t| {
        let fingerprint = p.fingerprint(t, &[]);
        assert_eq!(fingerprint, p.compile_target(t, &[]).fingerprint);
        fingerprint
    };
    // Another blocker's list changing leaves this one alone...
    let other = make("##.a", "##.b\n##.c");
    assert_eq!(fp(&base, 0), fp(&other, 0));
    assert_ne!(fp(&base, 1), fp(&other, 1));
    // ...unless it brings an exception this blocker copies (#836).
    let exception = make("##.a", "##.b\n#@#.a");
    assert_ne!(fp(&base, 0), fp(&exception, 0));
    // ...or a block, which goes to the blocker that holds the plan's.
    let block = make("##.a", "##.b\n||b.example^");
    assert_ne!(rules(&base, 0), rules(&block, 0));
    assert_ne!(fp(&base, 0), fp(&block, 0));
    // ...or takes over a rule this blocker compiled (#681): the first
    // list in compile order owns a rule both have.
    let make_reversed = |first: &str| {
        plan(
            json!([{"id":"b", "text":first}, {"id":"a", "text":"##.a\n##.x"}]),
            json!([{"slot":1,"lists":[{"list":1}]}, {"slot":2,"lists":[{"list":0}]}]),
            json!({}),
        )
    };
    let (before, after) = (make_reversed("##.b"), make_reversed("##.b\n##.a"));
    assert_ne!(rules(&before, 0), rules(&after, 0));
    assert_ne!(fp(&before, 0), fp(&after, 0));
}

#[test]
fn duplicate_owner_survives_multiple_targets() {
    let plan = plan(
        json!([{ "id":"same", "text":"||example.com^" }]),
        json!([
            {"slot":1,"lists":[{"list":0}]}, {"slot":2,"lists":[{"list":0}]}
        ]),
        json!({}),
    );
    assert_eq!(rules(&plan, 0).len(), 2);
    assert!(rules(&plan, 1).is_empty());
}

#[test]
fn shared_exception_rules_count_once_across_targets() {
    let plan = plan(
        json!([
            {"id":"list", "text":"||ads.example^\n@@||safe.example^\nexample.com#@#.ad-box"}
        ]),
        json!([
            {"slot":1,"lists":[{"list":0}]},
            {"slot":2,"lists":[{"list":0}]},
            {"slot":3,"lists":[{"list":0}]}
        ]),
        json!({}),
    );
    let total: u64 = (0..3)
        .map(|t| plan.compile_target(t, &[]).admitted.get("list").copied().unwrap_or(0))
        .sum();
    assert_eq!(total, 3);
}

#[test]
fn admission_counts_first_copy_and_preserves_runtime_rules() {
    let plan = plan(
        json!([
            {"id":"first", "text":"||ads.example^\nexample.com##+js(set, foo, bar)"},
            {"id":"second", "text":"||ads.example^\n||other.example^"}
        ]),
        json!([{"slot":1,"lists":[{"list":0},{"list":1}]}]),
        json!({}),
    );
    let output = plan.compile_target(0, &[]);
    assert_eq!(output.admitted["first"], 2);
    assert_eq!(output.admitted["second"], 1);
    assert!(output
        .output
        .runtime
        .iter()
        .any(|rule| rule.contains("+js(set, foo, bar)")));
}

#[test]
fn affinity_lists_are_not_cross_target_deduplicated() {
    let plan = plan(
        json!([{"id":"affinity", "text":"!#safari_cb_affinity(social)\n||ads.example^"}]),
        json!([{"slot":3,"lists":[]},{"slot":3,"lists":[]}]),
        json!({}),
    );
    assert_eq!(rules(&plan, 0).len(), 2);
    assert_eq!(rules(&plan, 1).len(), 2);
}

#[test]
fn exclusion_segment_and_other_rules_are_ordered() {
    let plan = plan(
        json!([
            {"id":"excluded", "text":"||tracker.net^\n||scoped.net^$domain=news.org", "scope":{"exclude":["example.com", "shop.*"]}},
            {"id":"other", "text":"||other.net^"}
        ]),
        json!([{"slot":1,"lists":[{"list":0},{"list":1}]}]),
        json!({}),
    );
    let rules = rules(&plan, 0);
    assert_eq!(rules[0]["action"]["type"], "block");
    assert_eq!(rules[1]["action"]["type"], "block");
    assert_eq!(rules[2]["action"]["type"], "ignore-previous-rules");
    assert!(rules[2]["trigger"]["if-domain"].is_array());
    assert!(rules[3]["trigger"]["if-top-url"].is_array());
    assert!(rules[4..].iter().any(|rule| rule["trigger"]["url-filter"]
        .as_str()
        .unwrap()
        .contains("other")));
    assert_eq!(plan.compile_target(0, &[]).admitted["excluded"], 2);
}

#[test]
fn small_multi_slot_plan_isolates_cosmetics_and_blocks_subframes_on_safari_18() {
    let mut lines: Vec<String> = (0..12).map(|i| format!("||ad{i}.example^")).collect();
    lines.push("news.example##.banner".into());
    let plan = plan(
        json!([{"id":"small", "text": lines.join("\n")}]),
        json!([{"slot":1,"lists":[{"list":0}]}, {"slot":2,"lists":[]}]),
        json!({}),
    );
    let r0 = rules(&plan, 0);
    let r1 = rules(&plan, 1);
    let (net_slot, cos_slot) = if r0.iter().any(|r| r["action"]["type"] == "css-display-none") {
        (&r1, &r0)
    } else {
        (&r0, &r1)
    };
    assert!(cos_slot.iter().any(|r| r["action"]["type"] == "css-display-none"));
    assert!(net_slot.iter().all(|r| r["action"]["type"] != "css-display-none"));
    // Network slot uses TopDocBarrier so untyped host blocks omit resource-type.
    assert!(net_slot.iter().any(|r| r["action"]["type"] == "ignore-previous-rules"
        && r["trigger"]["load-context"] == json!(["top-frame"])));
    assert!(net_slot.iter().any(|r| r["action"]["type"] == "block" && r["trigger"]["resource-type"].is_null()));

    // Non-barrier single-slot blocker on Safari 18 still blocks child-frame ad iframes.
    let single = plan_single(lines.join("\n"));
    assert!(single.iter().any(|r| r["action"]["type"] == "block"
        && r["trigger"]["resource-type"] == json!(["document"])
        && r["trigger"]["load-context"] == json!(["child-frame"])));
    assert!(!single.iter().any(|r| r["action"]["type"] == "block"
        && r["trigger"]["load-context"] == json!(["top-frame"])));
}

#[test]
fn every_blocker_cosmetics_route_to_cosmetic_target_and_keep_empty_slots_empty() {
    let mut lines: Vec<String> = (0..20).map(|i| format!("||ad{i}.example^")).collect();
    lines.push("news.example##.banner".into());
    let plan = plan(
        json!([{"id":"main", "text": lines.join("\n")}]),
        json!([
            {"slot":1,"lists":[{"list":0}]},
            {"slot":2,"lists":[]},
            {"slot":3,"lists":[]},
            {"slot":4,"lists":[]},
            {"slot":5,"lists":[]}
        ]),
        json!({}),
    );
    let compat = Extra {
        text: "##.compat-hide\n@@||safe.example^$document\nexample.com##+js(set, ok, 1)\n||compat-ad.example^\n".into(),
        trusted: true,
        every_blocker: true,
    };
    let outputs: Vec<_> = (0..5).map(|t| plan.compile_target(t, std::slice::from_ref(&compat))).collect();
    let rule_lists: Vec<Vec<Value>> = outputs
        .iter()
        .map(|o| {
            let s = o.output.webkit.as_str();
            if s.is_empty() { Vec::new() } else { serde_json::from_str(s).unwrap() }
        })
        .collect();
    // Exactly one slot carries cosmetics (including compat-hide).
    let hide_slots: Vec<usize> = rule_lists
        .iter()
        .enumerate()
        .filter(|(_, rs)| rs.iter().any(|r| r["action"]["type"] == "css-display-none"))
        .map(|(i, _)| i)
        .collect();
    assert_eq!(hide_slots.len(), 1, "cosmetics must stay isolated on one slot: {hide_slots:?}");
    assert!(rule_lists[hide_slots[0]].iter().any(|r| r["action"]["selector"] == ".compat-hide"));
    // Network slot stays cosmetic-free and uses TopDocBarrier (untyped host blocks omit resource-type).
    let net_slot = rule_lists
        .iter()
        .position(|rs| rs.iter().any(|r| r["action"]["type"] == "block"))
        .expect("network slot");
    assert!(rule_lists[net_slot].iter().all(|r| r["action"]["type"] != "css-display-none"));
    assert!(rule_lists[net_slot].iter().any(|r| r["action"]["type"] == "block" && r["trigger"]["resource-type"].is_null()));
    // Unused slots stay completely empty (0 Safari rules, 0 runtime scriptlets).
    let empty_slots = rule_lists.iter().filter(|rs| rs.is_empty()).count();
    assert_eq!(empty_slots, 3, "unused slots must remain empty: {:?}", rule_lists.iter().map(Vec::len).collect::<Vec<_>>());
    // Compat scriptlet emitted once across the plan.
    let scriptlet_slots = outputs.iter().filter(|o| o.output.runtime.iter().any(|r| r.contains("+js(set, ok, 1)"))).count();
    assert_eq!(scriptlet_slots, 1);
}

fn plan_single(text: String) -> Vec<Value> {
    let p = plan(
        json!([{"id":"single", "text": text}]),
        json!([{"slot":1,"lists":[{"list":0}]}]),
        json!({}),
    );
    rules(&p, 0)
}

/// WebKit applies a hide matching any load to the page, so a hide
/// exception covers every load of its page; it may then cancel nothing
/// but hides, so every block of the blocker (the #925 segment, extras,
/// copied rules, generic blocks) comes after it.
#[test]
fn hide_exceptions_cover_every_load_and_precede_every_block() {
    let plan = plan(
        json!([
            {"id":"excluded", "text":"||tracker.net^\n/banner.", "scope":{"exclude":["shop.example"]}},
            {"id":"own", "text":"/ads.js\n##.ad\nsite.example##.specific\n@@||site.example^$generichide\n@@||site.example^$genericblock\n@@||page.example^$elemhide"},
            {"id":"other", "text":"@@||cdn.example/ads.js"}
        ]),
        json!([{"slot":1,"lists":[{"list":0},{"list":1}]},{"slot":2,"lists":[{"list":2}]}]),
        json!({}),
    );
    let extra = Extra { text: "||extra.example^\n/extra-ad.".into(), trusted: true, every_blocker: false };
    let output = plan.compile_target(0, &[extra]).output.webkit;
    let rules: Vec<Value> = serde_json::from_str(output.as_str()).unwrap();
    let hide_exception = |r: &Value| {
        r["action"]["type"] == "ignore-previous-rules"
            && r["trigger"]["url-filter"] == ".*"
            && ["site", "page"].iter().any(|h| r["trigger"]["if-top-url"].to_string().contains(h))
            && r["trigger"]["resource-type"].is_null()
            && r["trigger"]["if-domain"].is_null()
    };
    let generic_exc = rules.iter().position(|r| hide_exception(r) && r["trigger"]["if-top-url"].to_string().contains("site")).expect("generichide");
    let specific_hide = rules.iter().position(|r| r["action"]["selector"] == ".specific").expect("specific hide");
    let elem_exc = rules.iter().position(|r| hide_exception(r) && r["trigger"]["if-top-url"].to_string().contains("page")).expect("elemhide");
    let first_block = rules.iter().position(|r| r["action"]["type"] == "block").unwrap();
    assert!(generic_exc < specific_hide && specific_hide < elem_exc && elem_exc < first_block, "{rules:?}");
    assert!(rules[..first_block].iter().all(|r| hide_exception(r) || r["action"]["type"] == "css-display-none"));
    for text in ["tracker", "banner", "extra", "cdn\\\\.example", "ads\\\\.js"] {
        assert!(output.as_str().contains(text), "{text}: {rules:?}");
    }
}

/// A list without plain blocks has nothing for an ignore rule to lift, so
/// the segment goes to a list that has some.
#[test]
fn segment_needs_plain_blocks() {
    let plan = plan(
        json!([
            {"id":"big", "text":"||a.net^$badfilter\n||b.net^$popup\n||c.net^$domain=x.org", "scope":{"exclude":["skip.org"]}},
            {"id":"small", "text":"||d.net^", "scope":{"exclude":["other.org"]}}
        ]),
        json!([{"slot":1,"lists":[{"list":0},{"list":1}]}]),
        json!({}),
    );
    let ignores: Vec<Value> = rules(&plan, 0).into_iter().filter(|r| r["action"]["type"] == "ignore-previous-rules").collect();
    assert!(!ignores.is_empty());
    assert!(ignores.iter().all(|r| r.to_string().contains("other.org")), "{ignores:?}");
}

#[test]
fn selected_scope_and_cosmetic_preferences() {
    let selected = plan(
        json!([{ "id":"list", "text":"||tracker.net^$domain=example.com\nexample.com##.specific\nother.org##.gone", "scope":{"only":["sub.example.com"]}}, {"id":"generic", "text":"##.generic"}]),
        json!([{"slot":1,"lists":[{"list":0},{"list":1}]}]),
        json!({"generic":false}),
    );
    let output = selected.compile_target(0, &[]);
    let json = crate::webkit::to_json(&output.output.webkit);
    assert!(json.contains("sub\\\\.example\\\\.com"));
    assert!(json.contains("\"*sub.example.com\""));
    assert!(json.contains(".specific"));
    assert!(!json.contains("other.org"));
    assert!(!json.contains(".generic"));
    assert!(output.output.runtime.is_empty());

    // #899 reaches runtime rules too.
    let scoped = plan(
        json!([{"id":"list", "text":"example.com##div:has-text(Ad)"}]),
        json!([{"slot":1,"lists":[{"list":0}]}]),
        json!({"exclude": ["sub.example.com"]}),
    );
    let runtime = scoped.compile_target(0, &[]).output.runtime;
    assert!(
        runtime.contains(&"example.com,~sub.example.com##div:has-text(Ad)".to_string()),
        "{runtime:?}"
    );
}

/// The runtime engine reads popup rules and page exceptions from their raw
/// lines, so a list's site scope has to reach those lines too.
#[test]
fn site_scope_reaches_runtime_network_rules() {
    let text = "||pop.net^$popup\n||only.net^$popup,domain=a.org|b.org\n||imp.net^$popup,important,domain=imp.org\n@@||page.org^$elemhide\n@@$popup,domain=c.org";
    let engine = |scope: Value| {
        let plan = plan(json!([{"id":"list", "text":text, "scope":scope}, {"id":"other", "text":"||c.net^$popup"}]), json!([{"slot":1,"lists":[{"list":0},{"list":1}]}]), json!({}));
        crate::runtime::Engine::build(&plan.compile_target(0, &[]).output.runtime)
    };
    let blocked = |e: &crate::runtime::Engine, opener: &str, target: &str| {
        e.lookup(&format!("wbe-popup-https://{opener}/#https://{target}/x")).popup_blocked == Some(true)
    };
    let elemhide = |e: &crate::runtime::Engine, page: &str| e.lookup(&format!("https://{page}/")).generichide;
    let excluded = engine(json!({"exclude":["example.org", "a.org", "page.org", "c.org", "sub.imp.org"]}));
    assert!(blocked(&excluded, "imp.org", "imp.net"));
    assert!(!blocked(&excluded, "sub.imp.org", "imp.net"));
    assert!(blocked(&excluded, "news.org", "pop.net"));
    assert!(!blocked(&excluded, "example.org", "pop.net"));
    assert!(!blocked(&excluded, "a.org", "only.net"));
    assert!(blocked(&excluded, "b.org", "only.net"));
    assert!(!elemhide(&excluded, "page.org"));
    assert!(blocked(&excluded, "c.org", "c.net"));

    let only = engine(json!({"only":["example.org", "b.org", "page.org"]}));
    assert!(blocked(&only, "example.org", "pop.net"));
    assert!(!blocked(&only, "news.org", "pop.net"));
    assert!(!blocked(&only, "a.org", "only.net"));
    assert!(blocked(&only, "b.org", "only.net"));
    assert!(elemhide(&only, "page.org"));
    assert!(blocked(&only, "c.org", "c.net"));

    let elsewhere = engine(json!({"only":["example.org"]}));
    assert!(!elemhide(&elsewhere, "page.org"));
}

#[test]
fn selected_scope_discards_disjoint_rules_and_supports_entities() {
    let plan = plan(
        json!([{ "id":"list", "text":"||tracker.net^$domain=example.com\nother.org##.gone", "scope":{"only":["example.*"]}}]),
        json!([{"slot":1,"lists":[{"list":0}]}]),
        json!({}),
    );
    let output = crate::webkit::to_json(&plan.compile_target(0, &[]).output.webkit);
    assert!(output.contains("example"), "{output}");
    assert!(!output.contains("gone"), "{output}");
}

#[test]
fn site_scope_cases() {
    // (rule, exclude, only, expected substring or None when dropped)
    let cases: [(&str, &[&str], Option<&[&str]>, Option<&str>); 9] = [
        ("##.ad", &[], Some(&["amazon.*"]), Some("amazon.*##.ad")), // #1032
        (
            "amazon.*##.ad",
            &[],
            Some(&["amazon.it"]),
            Some("amazon.it##.ad"),
        ), // #1031
        (
            "amazon.it,ebay.it##.ad",
            &[],
            Some(&["amazon.*"]),
            Some("amazon.it##.ad"),
        ),
        (
            "amazon.it,ebay.it##.ad",
            &["amazon.*"],
            None,
            Some("ebay.it##.ad"),
        ),
        ("##.ad", &["amazon.*"], None, Some("~amazon.*##.ad")),
        ("~example.com##.ad", &[], Some(&["example.com"]), None),
        ("other.test##.ad", &[], Some(&["example.com"]), None),
        (
            "example.com##+js(set, a, 1)",
            &[],
            Some(&["news.example.com"]),
            Some("news.example.com##+js(set, a, 1)"),
        ),
        (
            "amazon.it##.ad",
            &["notamazon.*", "amazon.it.example.com"],
            None,
            Some("amazon.it##.ad"),
        ),
    ];
    for (rule, exclude, only, expected) in cases {
        let scope = match only {
            Some(only) => json!({"exclude": exclude, "only": only}),
            None => json!({"exclude": exclude}),
        };
        let plan = plan(
            json!([{"id":"list", "text": rule, "scope": scope}]),
            json!([{"slot":1,"lists":[{"list":0}]}]),
            json!({}),
        );
        let kept: Vec<String> = included(&plan, 0, 0)
            .iter()
            .map(|r| raw(r).to_string())
            .collect();
        match expected {
            Some(expected) => assert!(kept.iter().any(|r| r == expected), "{rule}: {kept:?}"),
            None => assert!(kept.is_empty(), "{rule}: {kept:?}"),
        }
    }
}

#[test]
fn replication_matches_both_prefix_directions() {
    let plan = plan(
        json!([
            {"id":"blocks", "text":"||one.test/path\n||two.test/path/deep"},
            {"id":"exceptions", "text":"@@||one.test/path/deep\n@@||two.test/path\n@@||other.test^"}
        ]),
        json!([{"slot":1,"lists":[{"list":0}]},{"slot":2,"lists":[{"list":1}]}]),
        json!({}),
    );
    let output = crate::webkit::to_json(&plan.compile_target(0, &[]).output.webkit);
    let ignores = output.matches("ignore-previous-rules").count();
    assert!(output.contains("one\\\\.test/path/deep") && ignores == 4, "{output}");
    assert!(!output.contains("other\\\\.test"), "{output}");
}

#[test]
fn segment_blocks_honor_badfilters_of_other_lists() {
    let plan = plan(
        json!([
            { "id":"big", "text":"||cdn.example^\n||keep.example^", "scope":{"exclude":["other.org"]}},
            { "id":"fix", "text":"||cdn.example^$badfilter"}
        ]),
        json!([{"slot":1,"lists":[{"list":0},{"list":1}]}]),
        json!({}),
    );
    let out = crate::webkit::to_json(&plan.compile_target(0, &[]).output.webkit);
    assert!(out.contains("keep") && !out.contains("cdn"), "{out}");
}

#[test]
fn segment_block_survives_cosmetic_exception() {
    let plan = plan(
        json!([{ "id":"list", "text":"||cdn.example^\n@@||example.com^$generichide", "scope":{"exclude":["other.org"]}}]),
        json!([{"slot":1,"lists":[{"list":0}]}]),
        json!({}),
    );
    let rules = rules(&plan, 0);
    let block = rules
        .iter()
        .position(|r| r["action"]["type"] == "block")
        .unwrap();
    for r in &rules[block + 1..] {
        if r["action"]["type"] == "ignore-previous-rules"
            && r["trigger"]["if-domain"]
                .to_string()
                .contains("example.com")
        {
            assert_eq!(
                r["trigger"]["resource-type"],
                json!(["document"]),
                "{rules:?}"
            );
        }
    }
}

#[test]
fn exception_lifts_segment_subresource_block_without_affecting_top_document() {
    // An untyped `||host^` does not block top-level navigation (#1234), and
    // `@@||host^` lifts subresource blocks without matching top-level documents.
    let plan = plan(
        json!([{"id":"a", "text":"||cdn.example^", "scope":{"exclude":["other.com"]}},
               {"id":"b", "text":"@@||cdn.example^"}]),
        json!([{"slot":1,"lists":[{"list":0},{"list":1}]}]),
        json!({}),
    );
    assert!(!verdict(&plan, "https://cdn.example/", "https://cdn.example/", "document", false).blocked);
    assert!(!verdict(&plan, "https://cdn.example/a.js", "https://news.example/", "script", false).blocked);
    let rules = rules(&plan, 0);
    assert!(rules.iter().any(|r| r["action"]["type"] == "ignore-previous-rules"
        && r["trigger"]["resource-type"].is_array()
        && r["trigger"]["url-filter"].as_str().unwrap().contains("cdn")), "{rules:?}");
}

#[test]
fn important_block_honors_excluded_subdomain() {
    let plan = plan(
        json!([{ "id":"list", "text":"||cdn.example^$script,domain=example.com,important", "scope":{"exclude":["shop.example.com"]}}]),
        json!([{"slot":1,"lists":[{"list":0}]}]),
        json!({}),
    );
    let rules = rules(&plan, 0);
    let exception = rules.iter().rposition(|r| {
        r["action"]["type"] == "ignore-previous-rules"
            && r["trigger"]["if-top-url"]
                .to_string()
                .contains("shop\\\\.example\\\\.com")
    });
    let block = rules.iter().rposition(|r| r["action"]["type"] == "block");
    assert!(exception > block, "{rules:?}");
}

#[test]
fn scoped_parent_gets_subdomain_companion() {
    let plan = plan(
        json!([{ "id":"list", "text":"||tracker.net^$domain=example.com", "scope":{"exclude":["sub.example.com"]}}]),
        json!([{"slot":1,"lists":[{"list":0}]}]),
        json!({}),
    );
    let rules = rules(&plan, 0);
    assert!(rules
        .iter()
        .any(|rule| rule["action"]["type"] == "ignore-previous-rules"
            && rule["trigger"]["if-top-url"]
                .to_string()
                .contains("sub\\\\.example\\\\.com")));
}

#[test]
fn affinity_routes_social_and_security_to_slot_three() {
    let plan = plan(
        json!([{ "id":"list", "text":"!#safari_cb_affinity(social)\n||social.test^\n!#safari_cb_affinity(security)\n||security.test^\n!#safari_cb_affinity(privacy)\n||privacy.test^" }]),
        json!([{"slot":3,"lists":[]},{"slot":2,"lists":[]}]),
        json!({}),
    );
    let social = crate::webkit::to_json(&plan.compile_target(0, &[]).output.webkit);
    assert!(
        social.contains("social") && social.contains("security") && !social.contains("privacy")
    );
    assert!(
        crate::webkit::to_json(&plan.compile_target(1, &[]).output.webkit).contains("privacy")
    );
}

#[test]
fn distinct_exception_contexts_keep_both_hides() {
    let plan = plan(
        json!([{ "id":"left", "text":"##.ad\n#@#.other" }, {"id":"right", "text":"##.ad"}]),
        json!([{"slot":1,"lists":[{"list":0}]},{"slot":2,"lists":[{"list":1}]}]),
        json!({}),
    );
    for t in 0..2 {
        assert!(rules(&plan, t).iter().any(|rule| rule["action"]["type"] == "css-display-none"));
    }
}

fn actions(plan: &Plan, target: usize) -> Vec<String> {
    rules(plan, target).iter().map(|rule| rule["action"]["type"].as_str().unwrap().to_owned()).collect()
}

/// The blocks an exception can reach go to one blocker with it: those not
/// anchored at a host and those on the site the exception names. The
/// other blocker then needs no copy of the exception.
#[test]
fn blocks_exceptions_reach_share_one_blocker() {
    // Room in the wide blocker for what it takes and no more.
    let plan = plan_within(
        11,
        json!([{ "id":"left", "text":"||plain.example^\n@@||cdn.ads.example/ok.js" },
               { "id":"right", "text":"||ads.example^\n/banner.\n||other.example^\n||com/track.js" }]),
        json!([{"slot":1,"lists":[{"list":0}]},{"slot":2,"lists":[{"list":1}]}]),
    );
    let filters = |t| rules(&plan, t).iter().map(|rule| rule["trigger"]["url-filter"].as_str().unwrap().to_owned()).collect::<Vec<_>>().join(" ");
    let (wide, other) = (filters(0), filters(1));
    for taken in ["ads\\.example[", "banner", "com/track", "ok\\.js"] {
        assert!(wide.contains(taken) && !other.contains(taken), "{taken}: {wide} / {other}");
    }
    // The two blocks no exception reaches: wherever there is room.
    for rest in ["plain", "other"] {
        assert!(wide.contains(rest) != other.contains(rest), "{rest}: {wide} / {other}");
    }
    assert!(actions(&plan, 1).iter().all(|action| action == "block"));
    // A list whose blocks moved is still counted where they went.
    let admitted = |t: usize| plan.compile_target(t, &[]).admitted.values().sum::<u64>();
    assert_eq!(admitted(0) + admitted(1), 6);
}

fn packing_request(affinity: usize, ordinary: usize, bytes: usize, limit: usize) -> PlanRequest {
    let fixed: String = (0..affinity).map(|i| format!("||fixed{i}.example^\n")).collect();
    let moving: String = (0..ordinary).map(|i| format!("||host{i}.example/download/{}^$document\n", "a".repeat(200))).collect();
    serde_json::from_value(json!({
        "safari": [18, 0], "limits": {"rules": limit, "bytes": bytes},
        "lists": [
            {"id": "fixed", "text": format!("!#safari_cb_affinity(security)\n{fixed}")},
            {"id": "moving", "text": moving},
            {"id": "exceptions", "text": "@@||host1.example/download/$document\n@@/download/*allowed$document\n||host1.example/download/$document,badfilter"}
        ],
        "targets": (0..5).map(|t| json!({"slot": t + 1, "lists": [
            {"list": 0, "shard": [t, 5]}, {"list": 1, "shard": [t, 5]}, {"list": 2}
        ]})).collect::<Vec<_>>()
    })).unwrap()
}

fn union(plan: &Plan) -> HashSet<String> {
    (0..plan.target_count()).flat_map(|t| rules(plan, t)).map(|r| r.to_string()).collect()
}

#[test]
fn measured_bytes_repack_and_preserve_union_and_exceptions() {
    let mut request = packing_request(0, 300, 75_000, 150_000);
    request.lists[1].scope.exclude.push("bypass.example".into());
    let mut reference = request.clone();
    reference.limits.rules = 0;
    let reference = Plan::new(reference);
    let mut packed = Plan::new(request);
    packed.check_capacity().unwrap();
    let actual = union(&packed);
    assert!(actual.iter().any(|rule| rule.contains("ignore-previous-rules")));
    assert_eq!(actual, union(&reference));
    assert!((0..5).all(|t| packed.check_output(&packed.compile_target(t, &[]).output).is_ok()));
    // Recreate the estimator's allocation to show the failure this protects.
    packed.wide = packed.wide();
    packed.duplicates = packed.duplicate_rules();
    assert!(packed.sizes().iter().any(|s| !s.within(&packed.limits)));
}

#[test]
fn fixed_affinity_occupancy_reduces_shared_capacity() {
    let mut request = packing_request(100, 400, 1_000_000, 150);
    request.lists[1].text = (0..400).map(|i| format!("||moving{i}.example^\n")).collect();
    let mut reference = request.clone();
    reference.limits.rules = 0;
    let reference = Plan::new(reference);
    let mut packed = Plan::new(request);
    packed.check_capacity().unwrap();
    assert_eq!(union(&packed), union(&reference));
    for t in 0..5 {
        let output = packed.compile_target(t, &[]);
        packed.check_output(&output.output).unwrap();
        assert_eq!(rules(&packed, t).iter().filter(|r| r.to_string().contains("fixed")).count(), if t == 2 {100} else {0});
    }
    packed.wide = packed.wide();
    packed.duplicates = packed.duplicate_rules();
    assert!(packed.sizes()[2].rules > 150.0);
}

#[test]
fn affinity_outside_shared_pool_and_impossible_selections() {
    // Ordinary rules initially occupy slot 1, with fixed security in slot 3.
    let packed = Plan::new(packing_request(100, 10, 1_000_000, 150));
    packed.check_capacity().unwrap();
    assert_eq!(rules(&packed, 2).iter().filter(|r| r.to_string().contains("fixed")).count(), 100);
    // The retry is finite and reports failure, retaining every fixed rule.
    let impossible = Plan::new(packing_request(151, 10, 1_000_000, 150));
    assert!(impossible.check_capacity().is_err());
    assert!(impossible.compile_target(2, &[]).output.webkit.rules() >= 151);
    let impossible = Plan::new(packing_request(0, 400, 1_000_000, 100));
    assert!(impossible.check_capacity().is_err());
    let impossible = Plan::new(packing_request(0, 400, 100, 150));
    assert!(impossible.check_capacity().is_err());
}

/// Five blockers, with the one list whole in slot 1, as a real over-full
/// blocker is: sharding would already spread it below any fitting limit.
fn one_list_request(text: &str) -> PlanRequest {
    serde_json::from_value(json!({
        "safari": [18, 0], "limits": {"rules": 0, "bytes": 19_000_000},
        "lists": [{ "id": "ads", "text": text }],
        "targets": (0..5).map(|t| json!({"slot": t + 1, "lists": if t == 0 { json!([{"list": 0}]) } else { json!([]) }})).collect::<Vec<_>>()
    }))
    .unwrap()
}

/// 600 blocks outside any host, padded to `pad` characters, 20 host
/// blocks, and exceptions on one host and on one path.
fn wide_text(pad: usize) -> String {
    let filler = "a".repeat(pad);
    let blocks: String = (0..600).map(|i| format!("/ads{i}/{filler}banner.\n")).collect();
    let hosts: String = (1..=20).map(|i| format!("||h{i}.example^\n")).collect();
    blocks + &hosts + "@@||h1.example^\n@@/allowed/*/ok.js\n"
}

fn wide_urls(pad: usize) -> Vec<String> {
    let filler = "a".repeat(pad);
    let mut urls: Vec<String> = [0, 299, 599].iter().map(|i| format!("https://x.example/ads{i}/{filler}banner.gif")).collect();
    urls.extend((0..=20).map(|i| format!("https://h{i}.example/a.js")));
    urls.push("https://x.example/allowed/z/ok.js".into());
    urls
}

/// The rules and bytes the blockers of `request` take with no limit.
fn unlimited_totals(request: &PlanRequest) -> (usize, usize) {
    let mut request = request.clone();
    request.limits.rules = 0;
    let plan = Plan::new(request);
    (0..plan.target_count()).fold((0, 0), |(rules, bytes), t| {
        let output = plan.compile_target(t, &[]).output;
        (rules + output.webkit.rules(), bytes + output.webkit.as_str().len())
    })
}

/// `fraction` of the rules the blockers of `request` take with no limit.
fn share_of_rules(request: &PlanRequest, fraction: f64) -> usize {
    (unlimited_totals(request).0 as f64 * fraction) as usize
}

/// Plans `request`, which must fit, and checks it against one blocker
/// holding all its lists: each blocker is within the limits, the union of
/// rules is the unlimited plan's, and every probe load gets the oracle's
/// verdict. The oracle's slot holds both affinity types of these fixtures.
fn assert_matches_oracle(request: PlanRequest, urls: &[String]) -> Plan {
    let mut oracle = request.clone();
    oracle.limits.rules = 0;
    let lists: Vec<Value> = (0..oracle.lists.len()).map(|list| json!({"list": list})).collect();
    oracle.targets = vec![serde_json::from_value(json!({"slot": 3, "lists": lists})).unwrap()];
    let oracle = compiled_blockers(&Plan::new(oracle), &[]);
    let mut reference = request.clone();
    reference.limits.rules = 0;
    let reference = Plan::new(reference);
    let packed = Plan::new(request);
    packed.check_capacity().unwrap();
    for t in 0..packed.target_count() {
        packed.check_output(&packed.compile_target(t, &[]).output).unwrap();
    }
    // Exception copies take each blocker's own prune shape, so the blocks
    // are compared; the verdicts below cover the exceptions.
    let blocks = |plan: &Plan| -> HashSet<String> {
        (0..plan.target_count()).flat_map(|t| rules(plan, t))
            .filter(|rule| rule["action"]["type"] == "block")
            .map(|rule| rule.to_string())
            .collect()
    };
    assert_eq!(blocks(&packed), blocks(&reference));
    let blockers = compiled_blockers(&packed, &[]);
    let mut blocked = 0;
    for url in urls {
        for (top, resource, child) in [(PAGE, "script", false), (url.as_str(), "document", true)] {
            let want = judge(&oracle, url, top, resource, child);
            assert_eq!(judge(&blockers, url, top, resource, child), want, "{url} on {top} as {resource}");
            blocked += want.blocked as usize;
        }
    }
    assert!(blocked > 0);
    packed
}

/// A list over one slot's budget by the wide blocks alone: 0.45 of the
/// rules takes three blockers, each with a third and the exceptions.
#[test]
fn wide_set_over_one_slot_is_split() {
    let mut request = one_list_request(&wide_text(0));
    request.limits.rules = share_of_rules(&request, 0.45);
    assert_matches_oracle(request, &wide_urls(0));
}

/// The identity key: one site's blocks are over one slot, and the
/// exception on that site must not pin them to one blocker.
#[test]
fn one_site_over_one_slot_is_split() {
    let text = (0..600).map(|i| format!("||big.example/p{i}/\n")).collect::<String>() + "@@||big.example/ok/\n";
    let mut request = one_list_request(&text);
    request.limits.rules = share_of_rules(&request, 0.45);
    let urls: Vec<String> = (0..600)
        .step_by(150)
        .map(|i| format!("https://big.example/p{i}/a.js"))
        .chain(std::iter::once("https://big.example/ok/a.js".to_string()))
        .collect();
    assert_matches_oracle(request, &urls);
}

/// Only the bytes bind, so the packing must correct the byte estimate.
#[test]
fn bytes_only_limit_is_rebalanced() {
    let mut request = one_list_request(&wide_text(200));
    let bytes = unlimited_totals(&request).1;
    request.limits = Limits { rules: 150_000, bytes: (0.45 * bytes as f64) as usize };
    assert_matches_oracle(request, &wide_urls(200));
}

/// Affinity blocks stay in their slot while the wide set splits.
#[test]
fn affinity_stays_put_while_wide_splits() {
    let mut request = one_list_request(&wide_text(0));
    let secure: String = (0..100).map(|i| format!("||sec{i}.example^\n")).collect();
    request.lists.push(serde_json::from_value(json!({"id": "security", "text": format!("!#safari_cb_affinity(security)\n{secure}")})).unwrap());
    request.targets[2].lists.push(serde_json::from_value(json!({"list": 1})).unwrap());
    request.limits.rules = share_of_rules(&request, 0.5);
    let mut urls = wide_urls(0);
    urls.extend(["https://sec0.example/a.js".into(), "https://sec99.example/a.js".into()]);
    let packed = assert_matches_oracle(request, &urls);
    for t in 0..5 {
        let secured = rules(&packed, t).iter().filter(|rule| rule.to_string().contains("sec")).count();
        assert_eq!(secured, if t == 2 { 100 } else { 0 }, "slot {}", t + 1);
    }
}

/// No selection fits: the raw layout is kept, with nothing dropped.
#[test]
fn impossible_selection_keeps_the_raw_layout() {
    let mut request = one_list_request(&wide_text(0));
    let mut reference = request.clone();
    reference.limits.rules = 0;
    request.limits.rules = unlimited_totals(&request).0 / 6;
    let packed = Plan::new(request);
    assert_eq!(packed.capacity().expect("no packing fits").slots.len(), 5);
    assert!(packed.wide.is_none());
    assert_eq!(union(&packed), union(&Plan::new(reference)));
}

#[test]
fn packing_is_deterministic() {
    let build = || {
        let mut request = one_list_request(&wide_text(0));
        request.limits.rules = share_of_rules(&request, 0.45);
        Plan::new(request)
    };
    let (first, second) = (build(), build());
    first.check_capacity().unwrap();
    for t in 0..5 {
        assert_eq!(first.fingerprint(t, &[]), second.fingerprint(t, &[]));
    }
}

/// Clears the packing decision kept between plans, so a plan with these
/// inputs packs. Texts unique to a test keep other tests' decisions out.
fn clear_pack_cache() {
    *PACK_CACHE.lock().unwrap_or_else(PoisonError::into_inner) = None;
}

/// A target whose fingerprint and size `known_targets` gives is measured
/// from them and not compiled. With every target known, the packing is the
/// one the measured plan chose, and its last pass compiles nothing.
#[test]
fn known_targets_skips_recompiling_clean_targets_during_pack() {
    let text = format!("||known-targets.example^\n{}", wide_text(0));
    let mut request = one_list_request(&text);
    request.limits.rules = share_of_rules(&request, 0.45);
    request.cache_pack_outputs_max_bytes = 1 << 30;
    clear_pack_cache();
    let measured = Plan::with_cache(request.clone(), &ParseCache::default());
    measured.check_capacity().unwrap();
    // The measured plan's last pass compiled every target.
    let kept: Vec<Option<(u64, usize, usize)>> = measured
        .pack_outputs
        .lock()
        .unwrap()
        .iter()
        .map(|slot| slot.as_ref().map(|(fp, out)| (*fp, out.output.webkit.rules() as usize, out.output.webkit.as_str().len())))
        .collect();
    assert!(kept.iter().all(Option::is_some));
    request.known_targets = kept
        .iter()
        .map(|slot| slot.map(|(fp, rules, bytes)| KnownTarget { fingerprint: format!("{fp:016x}"), rules, bytes }))
        .collect();
    clear_pack_cache();
    let skipped = Plan::with_cache(request, &ParseCache::default());
    assert_eq!(skipped.capacity(), measured.capacity());
    assert_eq!(format!("{:?}", skipped.wide), format!("{:?}", measured.wide));
    assert!(skipped.pack_outputs.lock().unwrap().iter().all(Option::is_none));
}

/// The blocker `pack` compiles is kept for the first `compile_unless` of
/// it, which takes it, so that compile is free. Its output is the output
/// of a plan that packs without keeping anything.
#[test]
fn pack_cached_output_reused_by_compile_unless() {
    let text = format!("||reuse-cache.example^\n{}", wide_text(0));
    let mut request = one_list_request(&text);
    request.limits.rules = 150_000;
    request.cache_pack_outputs_max_bytes = 1 << 30;
    clear_pack_cache();
    let plan = Plan::with_cache(request.clone(), &ParseCache::default());
    assert!(plan.pack_outputs.lock().unwrap()[0].is_some());
    let taken = plan.compile_unless(0, &[], None).expect("nothing known");
    assert!(plan.pack_outputs.lock().unwrap()[0].is_none(), "taken once");

    request.cache_pack_outputs_max_bytes = 0;
    let fresh = Plan::with_cache(request, &ParseCache::default()).compile_target(0, &[]);
    assert_eq!(taken.fingerprint, fresh.fingerprint);
    assert_eq!(taken.admitted, fresh.admitted);
    assert_eq!(taken.output.webkit.as_str(), fresh.output.webkit.as_str());
    assert_eq!(taken.output.runtime.join("\n"), fresh.output.runtime.join("\n"));
    assert_eq!(
        serde_json::to_value(&taken.output.stats).unwrap(),
        serde_json::to_value(&fresh.output.stats).unwrap()
    );
    // Later compiles, and a known fingerprint, behave as before.
    let again = plan.compile_unless(0, &[], None).expect("compiles again");
    assert_eq!(again.output.webkit.as_str(), fresh.output.webkit.as_str());
    assert!(plan.compile_unless(0, &[], Some(fresh.fingerprint)).is_none());
}

/// A list file is mapped when its text is UTF-8 and compiles as its text
/// does. An empty file and a file with bad bytes compile too; the bad
/// bytes read as U+FFFD, as they did when the file was read onto the heap.
#[test]
fn mmap_list_file_plans_and_compiles() {
    let dir = std::env::temp_dir().join(format!("wbe-apply-mmap-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let file = |name: &str, bytes: &[u8]| {
        let path = dir.join(name);
        std::fs::write(&path, bytes).unwrap();
        path.to_str().unwrap().to_owned()
    };
    let from_file = |path: &str| {
        let request = json!({"safari": [18, 0], "lists": [{"id": "file", "path": path}], "targets": [{"slot": 1, "lists": [{"list": 0}]}]});
        Plan::with_cache(serde_json::from_value(request).unwrap(), &ParseCache::default())
    };
    let from_text = |text: &str| plan(json!([{"id": "file", "text": text}]), json!([{"slot": 1, "lists": [{"list": 0}]}]), json!({}));
    let webkit = |plan: &Plan| plan.compile_target(0, &[]).output.webkit.as_str().to_owned();

    let valid = from_file(&file("valid.txt", b"||mapped.example^\n||second.example^\n"));
    assert!(matches!(valid.texts[0].0, Backing::Mapped(_)));
    assert_eq!(rules(&valid, 0).len(), 4);
    assert_eq!(webkit(&valid), webkit(&from_text("||mapped.example^\n||second.example^\n")));

    let empty = from_file(&file("empty.txt", b""));
    assert!(matches!(empty.texts[0].0, Backing::Owned(_)));
    assert!(rules(&empty, 0).is_empty());

    let invalid = from_file(&file("invalid.txt", b"! caf\xe9 comment\n||lossy.example^\n"));
    assert!(matches!(invalid.texts[0].0, Backing::Owned(_)));
    assert_eq!(webkit(&invalid), webkit(&from_text("! caf\u{FFFD} comment\n||lossy.example^\n")));

    std::fs::remove_dir_all(&dir).unwrap();
}

/// An `every_blocker` extra with a block the wide set takes: the block
/// compiles in the one blocker that holds it, its exception where that
/// blocker needs it, and the verdicts match the one-blocker oracle.
#[test]
fn every_blocker_extra_follows_a_split_wide_set() {
    let mut request = one_list_request(&wide_text(0));
    request.limits.rules = share_of_rules(&request, 0.45);
    let extra = Extra { text: "/adpath/\n@@/adpath/ok.js\n".into(), trusted: true, every_blocker: true };
    let extras = std::slice::from_ref(&extra);
    let packed = Plan::new(request.clone());
    packed.check_capacity().unwrap();
    let mut oracle = request;
    oracle.limits.rules = 0;
    oracle.targets = vec![serde_json::from_value(json!({"slot": 3, "lists": [{"list": 0}]})).unwrap()];
    let oracle = compiled_blockers(&Plan::new(oracle), extras);
    let blockers = compiled_blockers(&packed, extras);
    let holding = |blockers: &[Vec<Value>], action: &str| {
        blockers.iter().filter(|rules| rules.iter().any(|r| {
            r["action"]["type"] == action && r["trigger"]["url-filter"].as_str().is_some_and(|f| f.contains("adpath"))
        })).count()
    };
    assert_eq!(holding(&blockers, "block"), 1, "the extra's block is in one blocker");
    assert_eq!(holding(&oracle, "block"), 1);
    assert!(holding(&blockers, "ignore-previous-rules") >= 1, "its exception is kept with it");
    // The wide set really split: the list's blocks are in more than one blocker.
    assert!(blockers.iter().filter(|rules| rules.iter().any(|r| r["trigger"]["url-filter"].as_str().is_some_and(|f| f.contains("/ads")))).count() >= 2);
    let mut urls = wide_urls(0);
    urls.extend(["https://x.example/adpath/gif.gif".into(), "https://x.example/adpath/ok.js".into()]);
    let tops = [PAGE, "https://news.example/", "https://x.example/"];
    let mut blocked = 0;
    for url in &urls {
        for top in tops {
            for (resource, child) in [("script", false), ("image", false), ("document", true)] {
                let want = judge(&oracle, url, top, resource, child);
                assert_eq!(judge(&blockers, url, top, resource, child), want, "{url} on {top} as {resource}");
                blocked += want.blocked as usize;
            }
        }
    }
    assert!(blocked > 0);
    assert!(!judge(&blockers, "https://x.example/adpath/ok.js", PAGE, "script", false).blocked);
    assert!(judge(&blockers, "https://x.example/adpath/gif.gif", PAGE, "script", false).blocked);
}

/// Each blocker with a block keeps the exceptions not anchored at a host,
/// so the blocks go to the fewest blockers that have room for them.
#[test]
fn blocks_go_to_the_fewest_blockers_with_room() {
    let text: String = (0..300).map(|i| format!("||host{i}.example^\n")).collect::<String>() + "@@/allowed/*/ok.js\n/wide/\n";
    let lists = json!([{ "id":"list", "text":text }]);
    let targets = json!((0..5).map(|t| json!({"slot": t + 1, "lists": [{"list": 0, "shard": [t, 5]}]})).collect::<Vec<_>>());
    let held = |plan: &Plan| -> Vec<usize> {
        (0..5).map(|t| actions(plan, t).iter().filter(|action| *action == "block").count()).collect()
    };
    // All of them fit one blocker, the only one with the exception then.
    // With the top-document barrier active, `/wide/` is a single block rule.
    let one = plan(lists.clone(), targets.clone(), json!({}));
    assert_eq!(held(&one), [301, 0, 0, 0, 0]);
    assert!((1..5).all(|t| actions(&one, t).is_empty()));
    // Room for 170 rules each: two blockers, as full as each other.
    let two = plan_within(243, lists.clone(), targets.clone());
    let counts = held(&two);
    assert_eq!(counts.iter().sum::<usize>(), 301);
    assert!(counts[..2].iter().all(|c| (130..170).contains(c)) && counts[2..] == [0, 0, 0], "{counts:?}");
    // The block not anchored at a host is in the wide blocker alone.
    assert!(serde_json::to_string(&rules(&two, 0)).unwrap().contains("wide"));
    assert!(!serde_json::to_string(&rules(&two, 1)).unwrap().contains("wide"));
    // Too little room anywhere: every blocker takes its part.
    let all = plan_within(60, lists, targets);
    assert!(held(&all).iter().all(|&c| c > 30), "{:?}", held(&all));
}

/// What a URL costs in Safari follows the automata of each blocker
/// (`regex::automaton_prefix`), and before the wide blocker every blocker
/// held one per wildcard exception of the plan. Three lists of the usual
/// shapes in three blockers: each wildcard filter is in one blocker.
#[test]
fn a_wildcard_filter_is_an_automaton_in_one_blocker() {
    let lines = |make: &dyn Fn(usize) -> String| (0..40).map(make).collect::<String>();
    let ads = lines(&|i| format!("||ads{i}.example^\n||cdn{i}.example/ad/*/banner.\n/ads{i}/*/pixel.\n@@||ads{i}.example/ok/*.js$domain=news{i}.example\n"));
    let privacy = lines(&|i| format!("||track{i}.example^\n||ads{i}.example/t/*.gif\n@@||track{i}.example/sdk/*/core.js\n@@||cdn{i}.example/ad/*/banner.png\n"));
    let unbreak = lines(&|i| format!("||log{i}.example^$third-party\n||log{i}.example/v*/beacon\n")) + "@@/player/*/ads.js$domain=video.example\n";
    let plan = Plan::new(serde_json::from_value(json!({
        "safari": [26, 0],
        "lists": [{"id":"ads", "text":ads}, {"id":"privacy", "text":privacy}, {"id":"unbreak", "text":unbreak}],
        "targets": [{"slot":1,"lists":[{"list":0}]}, {"slot":2,"lists":[{"list":1}]}, {"slot":3,"lists":[{"list":2}]}],
    })).unwrap());
    let shared = ["^[a-z]+://([a-z0-9._-]+\\.)?", ".*", ""];
    let automata = |t| -> FxHashSet<String> {
        let rules = rules(&plan, t);
        let prefixes = rules.iter().map(|r| crate::compile::regex::automaton_prefix(r["trigger"]["url-filter"].as_str().unwrap()));
        prefixes.filter(|p| !shared.contains(&p.as_str())).collect()
    };
    let per_blocker: Vec<FxHashSet<String>> = (0..3).map(automata).collect();
    let all: FxHashSet<&String> = per_blocker.iter().flatten().collect();
    // 40 each of `cdn/ad/*` (a block and its exception), `/ads/*`,
    // `ads/ok/*`, `track/sdk/*` and `log/v*`, and the one exception not
    // anchored at a host. The bare `||ads1.example^` covers `ads1/t/*`.
    assert_eq!(all.len(), 201);
    let counts: Vec<usize> = per_blocker.iter().map(FxHashSet::len).collect();
    // The first blocker is the wide one, and with room for every block it
    // holds them all, so no exception has a copy.
    assert_eq!(counts, [201, 0, 0]);
}

/// Text given to every blocker compiles each of its blocks in the one
/// blocker that holds it; its exceptions stay in each.
#[test]
fn text_for_every_blocker_keeps_wide_blocks_in_one() {
    let plan = plan(
        json!([{ "id":"left", "text":"||left.example^" }, { "id":"right", "text":"||right.example^" }]),
        json!([{"slot":1,"lists":[{"list":0}]},{"slot":2,"lists":[{"list":1}]}]),
        json!({}),
    );
    let text = "/pagead.js$script\n||extra.example^\n@@||right.example/ok.js";
    let compiled = |t, every_blocker| {
        let extra = Extra { text: text.into(), trusted: true, every_blocker };
        plan.compile_target(t, &[extra]).output.webkit.into_string()
    };
    assert!(compiled(0, true).contains("pagead") && compiled(1, false).contains("pagead"));
    // The other blocker has no block left for the exception to lift.
    let other = compiled(1, true);
    assert!(!other.contains("pagead") && !other.contains("extra") && !other.contains("ok"), "{other}");
}

/// Without room in the wide blocker, every blocker keeps its own lists.
#[test]
fn no_wide_blocker_past_the_limits() {
    let mut request: PlanRequest = serde_json::from_value(json!({
        "safari": [18, 0],
        "lists": [{ "id":"left", "text":"||plain.example^" }, { "id":"right", "text":"/banner." }],
        "targets": [{"slot":1,"lists":[{"list":0}]},{"slot":2,"lists":[{"list":1}]}],
    }))
    .unwrap();
    request.limits.rules = 1;
    let plan = Plan::new(request.clone());
    assert!(serde_json::to_string(&rules(&plan, 0)).unwrap().contains("plain"));
    assert!(serde_json::to_string(&rules(&plan, 1)).unwrap().contains("banner"));
    // A zero limit marks a blocker built outside the plan, even when no
    // block would go to the wide blocker.
    request.lists[1].text = "||other.example^".into();
    request.limits.rules = 0;
    let plan = Plan::new(request);
    assert!(serde_json::to_string(&rules(&plan, 0)).unwrap().contains("plain"));
    assert!(serde_json::to_string(&rules(&plan, 1)).unwrap().contains("other"));
}

#[test]
fn shards_share_exceptions_and_partition_blocks() {
    let text = (0..50)
        .map(|index| format!("||host{index}.example^"))
        .collect::<Vec<_>>()
        .join("\n")
        + "\n@@/allowed/";
    let plan = plan_within(
        40,
        json!([{ "id":"list", "text":text }]),
        json!([
            {"slot":1,"lists":[{"list":0,"shard":[0,2]}]}, {"slot":2,"lists":[{"list":0,"shard":[1,2]}]}
        ]),
    );
    let left = rules(&plan, 0);
    let right = rules(&plan, 1);
    for part in [&left, &right] {
        assert!(part
            .iter()
            .any(|rule| rule["action"]["type"] == "ignore-previous-rules"));
    }
    let blocks = |rules: &[Value]| {
        rules
            .iter()
            .filter(|rule| rule["action"]["type"] == "block")
            .map(|rule| rule["trigger"]["url-filter"].to_string())
            .collect::<HashSet<_>>()
    };
    let (left, right) = (blocks(&left), blocks(&right));
    assert!(left.is_disjoint(&right));
    assert_eq!(left.len() + right.len(), 50);
}

/// A page exception's pattern names the page, not the requests it lifts,
/// so it reaches every blocker whatever their blocks' hosts.
#[test]
fn replicates_page_exceptions_into_every_blocker() {
    let plan = plan(
        json!([
            {"id":"blocks", "text":"/ads.js\n##.ad"},
            {"id":"exceptions", "text":"@@||site.com^$document\n@@||page.com^$elemhide"}
        ]),
        json!([{"slot":1,"lists":[{"list":0}]},{"slot":2,"lists":[{"list":1}]}]),
        json!({}),
    );
    let left = crate::webkit::to_json(&plan.compile_target(0, &[]).output.webkit);
    assert!(left.contains("site\\\\.com[") && left.contains("page\\\\.com["), "{left}");
}

#[test]
fn replicates_matching_network_exceptions_only() {
    let plan = plan(
        json!([
            {"id":"blocks", "text":"||example.com^\n||prefix.test/path"},
            {"id":"exceptions", "text":"@@||sub.example.com^\n@@||prefix.test/path/more^\n@@||unrelated.test^"}
        ]),
        json!([{"slot":1,"lists":[{"list":0}]},{"slot":2,"lists":[{"list":1}]}]),
        json!({}),
    );
    let left = crate::webkit::to_json(&plan.compile_target(0, &[]).output.webkit);
    assert!(left.contains("sub") && left.contains("example"), "{left}");
    assert!(left.contains("more"), "{left}");
    assert!(!left.contains("unrelated"));
    assert!(rules(&plan, 1)
        .iter()
        .all(|rule| rule["action"]["type"] == "ignore-previous-rules"));
}

/// A host exception lifts a generic block of another blocker that names
/// no host (EasyList's `/adserver.` and uBO Quick Fixes' exception).
#[test]
fn replicates_host_exceptions_over_generic_blocks() {
    let plan = plan(
        json!([
            {"id":"easylist", "text":"/adserver.$~stylesheet,~xmlhttprequest,domain=~konograma.com"},
            {"id":"quick-fixes", "text":"@@||kupuvamsamo.online/adserver.js$domain=seirsanduk.com"}
        ]),
        json!([{"slot":1,"lists":[{"list":0}]},{"slot":2,"lists":[{"list":1}]}]),
        json!({}),
    );
    assert!(rules(&plan, 0).iter().any(|r| r["action"]["type"] == "ignore-previous-rules"
        && r["trigger"]["url-filter"].as_str().unwrap().contains("kupuvamsamo")));
}

/// The rules of each blocker of `plan` compiled with `extras`, in WebKit's order.
fn compiled_blockers(plan: &Plan, extras: &[Extra]) -> Vec<Vec<Value>> {
    (0..plan.target_count())
        .map(|t| serde_json::from_str(&crate::webkit::to_json(&plan.compile_target(t, extras).output.webkit)).unwrap())
        .collect()
}

fn host_of(url: &str) -> &str {
    url.split("://").nth(1).unwrap().split(['/', ':', '?']).next().unwrap()
}

/// Whether an if-domain entry names `host`: `*host` also matches its subdomains.
fn names(domain: &str, host: &str) -> bool {
    match domain.strip_prefix('*') {
        Some(base) => host == base || host.ends_with(&format!(".{base}")),
        None => host == domain,
    }
}

/// Whether a WebKit trigger matches a load of `url` on the page `top`.
fn list_of<'a>(trigger: &'a Value, key: &str) -> Option<Vec<&'a str>> {
    trigger[key].as_array().map(|items| items.iter().map(|v| v.as_str().unwrap()).collect())
}

/// A compiled pattern, built once per pattern: the differential test
/// evaluates the same few hundred thousand triggers.
fn regex(pattern: &str, case_insensitive: bool) -> ::regex::Regex {
    thread_local! {
        static CACHE: std::cell::RefCell<std::collections::HashMap<(String, bool), ::regex::Regex>> = Default::default();
    }
    CACHE.with(|cache| {
        cache
            .borrow_mut()
            .entry((pattern.to_owned(), case_insensitive))
            .or_insert_with(|| ::regex::RegexBuilder::new(pattern).case_insensitive(case_insensitive).build().unwrap())
            .clone()
    })
}

fn matches(trigger: &Value, url: &str, top: &str, resource: &str, child_frame: bool) -> bool {
    let (host, top_host) = (host_of(url), host_of(top));
    let site = |h: &str| crate::registrable_domain(h).unwrap_or(h).to_owned();
    let load = || if site(host) == site(top_host) { "first-party" } else { "third-party" };
    let context = if child_frame { "child-frame" } else { "top-frame" };
    let filter = trigger["url-filter"].as_str().unwrap();
    let case_sensitive = trigger["url-filter-is-case-sensitive"] == true;
    let page_matches = |u: &str| regex(u, false).is_match(top);
    let resource_matches = |t: &[&str]| {
        t.iter().any(|&rt| match rt {
            "raw" => matches!(resource, "fetch" | "websocket" | "other" | "ping" | "raw"),
            "top-document" => resource == "document" && !child_frame,
            "child-document" => resource == "document" && child_frame,
            other => other == resource,
        })
    };
    regex(filter, !case_sensitive).is_match(url)
        && list_of(trigger, "resource-type").is_none_or(|t| resource_matches(&t))
        && list_of(trigger, "load-type").is_none_or(|t| t.contains(&load()))
        && list_of(trigger, "load-context").is_none_or(|c| c.contains(&context))
        && list_of(trigger, "if-domain").is_none_or(|d| d.iter().any(|d| names(d, top_host)))
        && list_of(trigger, "unless-domain").is_none_or(|d| !d.iter().any(|d| names(d, top_host)))
        && list_of(trigger, "if-top-url").is_none_or(|u| u.iter().any(|u| page_matches(u)))
        && list_of(trigger, "unless-top-url").is_none_or(|u| !u.iter().any(|u| page_matches(u)))
}

/// What the blockers do to one load. Safari applies each blocker's rules
/// in order: `block` blocks, `ignore-previous-rules` cancels what its
/// blocker did before it, and `css-display-none` hides. A load is blocked
/// when some blocker ends blocked; `hidden` unions the hides.
#[derive(Debug, Default, PartialEq)]
struct Verdict {
    blocked: bool,
    hidden: std::collections::BTreeSet<String>,
}

fn judge(blockers: &[Vec<Value>], url: &str, top: &str, resource: &str, child_frame: bool) -> Verdict {
    let mut out = Verdict::default();
    for rules in blockers {
        let (mut blocked, mut hidden) = (false, std::collections::BTreeSet::new());
        for rule in rules.iter().filter(|rule| matches(&rule["trigger"], url, top, resource, child_frame)) {
            match rule["action"]["type"].as_str().unwrap() {
                "block" => blocked = true,
                "ignore-previous-rules" => {
                    blocked = false;
                    hidden.clear();
                }
                "css-display-none" => {
                    hidden.insert(rule["action"]["selector"].as_str().unwrap().to_owned());
                }
                other => panic!("unexpected action {other}"),
            }
        }
        out.blocked |= blocked;
        out.hidden.extend(hidden);
    }
    out
}

/// `judge` for the blockers of `plan`, with no extra text.
fn verdict(plan: &Plan, url: &str, top: &str, resource: &str, child_frame: bool) -> Verdict {
    judge(&compiled_blockers(plan, &[]), url, top, resource, child_frame)
}

fn request_with(lists: Value, targets: Value, rules: usize) -> PlanRequest {
    serde_json::from_value(json!({
        "safari": [26, 0], "lists": lists, "targets": targets, "limits": { "rules": rules }
    }))
    .unwrap()
}

/// The review's two lists: `/allowme/` blocks, and an exception in
/// `privacy` lifts `allow.js`. `rules` is the blocker limit.
fn affinity_request(rules: usize, targets: Value) -> PlanRequest {
    serde_json::from_value(json!({
        "safari": [26, 0],
        "lists": [
            { "id": "block", "text": "/allowme/" },
            { "id": "except", "text": "!#safari_cb_affinity(privacy)\n@@/allowme/allow" }
        ],
        "targets": targets,
        "limits": { "rules": rules, "bytes": 10000 }
    }))
    .unwrap()
}

const PAGE: &str = "https://site.example/";
const ALLOW: &str = "https://x.example/allowme/allow.js";
const OTHER: &str = "https://x.example/allowme/other.js";

#[test]
fn affinity_exception_reaches_the_blocker_holding_its_block() {
    let fixture = json!([
        { "slot": 1, "lists": [{ "list": 1, "shard": [0, 2] }] },
        { "slot": 2, "lists": [{ "list": 0 }, { "list": 1, "shard": [1, 2] }] }
    ]);
    let split = json!([
        { "slot": 1, "lists": [{ "list": 0 }, { "list": 1, "shard": [0, 2] }] },
        { "slot": 2, "lists": [{ "list": 1, "shard": [1, 2] }] }
    ]);
    let whole = json!([
        { "slot": 1, "lists": [{ "list": 0 }] },
        { "slot": 2, "lists": [{ "list": 1 }] }
    ]);
    for (rules, targets) in [(999, fixture), (0, split), (0, whole)] {
        let plan = Plan::new(affinity_request(rules, targets));
        assert!(!verdict(&plan, ALLOW, PAGE, "script", false).blocked, "limit {rules}: allow.js");
        assert!(verdict(&plan, OTHER, PAGE, "script", false).blocked, "limit {rules}: other.js");
    }
}

#[test]
fn packed_plan_matches_reference_verdicts() {
    // The exceptions are privacy-only, yet every blocker is assigned them.
    let mut packing = packing_request(0, 300, 75_000, 150);
    let mut oracle = packing.clone();
    oracle.limits.rules = 0;
    oracle.targets = vec![serde_json::from_value(json!({"slot": 1, "lists": [{"list": 0}, {"list": 1}, {"list": 2}]})).unwrap()];
    // The exceptions are privacy-only, yet every blocker is assigned them.
    packing.lists[2].text = format!("!#safari_cb_affinity(privacy)\n{}", packing.lists[2].text);
    let mut reference = packing.clone();
    reference.limits.rules = 0;
    let (packed, reference, oracle) = (Plan::new(packing), Plan::new(reference), Plan::new(oracle));
    packed.check_capacity().unwrap();
    // A top-level document is its own page, which the page exceptions name.
    let download = format!("https://host{{}}.example/download/{}/file", "a".repeat(200));
    for i in 0..3 {
        let url = download.replace("{}", &i.to_string());
        let got = verdict(&packed, &url, &url, "document", false);
        assert_eq!(got, verdict(&reference, &url, &url, "document", false), "host{i} against limits 0");
        assert_eq!(got, verdict(&oracle, &url, &url, "document", false), "host{i} against one blocker");
    }
    assert!(!verdict(&oracle, &download.replace("{}", "1"), &download.replace("{}", "1"), "document", false).blocked);
    assert!(verdict(&oracle, &download.replace("{}", "0"), &download.replace("{}", "0"), "document", false).blocked);
}

/// xorshift64 with a seed, so a failing case can be rerun from its number.
struct Xorshift(u64);

impl Xorshift {
    fn below(&mut self, n: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 % n as u64) as usize
    }
}

/// Two to five lists of host, path, exception and badfilter rules. Runs of
/// lines get a random affinity, and the second text is the same lists with
/// the affinity lines stripped: the oracle's text.
fn random_lists(rng: &mut Xorshift) -> (Vec<String>, Vec<String>) {
    const NAMES: [&str; 6] = ["general", "privacy", "social", "other", "custom", "security"];
    let (mut with, mut without) = (Vec::new(), Vec::new());
    for _ in 0..2 + rng.below(4) {
        let (mut text, mut plain) = (String::new(), String::new());
        for _ in 0..5 + rng.below(36) {
            if rng.below(3) == 0 {
                // Affinity 0 is none: the directive with no types.
                let mask = if rng.below(3) == 0 { 0 } else { 1 + rng.below(63) };
                let types: Vec<&str> = (0..6).filter(|b| mask >> b & 1 == 1).map(|b| NAMES[b]).collect();
                text += &if types.is_empty() {
                    "!#safari_cb_affinity\n".to_string()
                } else {
                    format!("!#safari_cb_affinity({})\n", types.join(","))
                };
            }
            let i = rng.below(6);
            let line = match rng.below(5) {
                0 => format!("||h{i}.example^"),
                1 => format!("/p{i}/"),
                2 => format!("@@||h{i}.example^"),
                3 => format!("@@/p{i}/ok"),
                _ => format!("||h{i}.example^$badfilter"),
            };
            text += &format!("{line}\n");
            plain += &format!("{line}\n");
        }
        with.push(text);
        without.push(plain);
    }
    (with, without)
}

/// Five blockers (slots 1 to 5). Each list is whole in a random set of them,
/// or sharded over distinct ones, so every list reaches some blocker.
fn random_targets(rng: &mut Xorshift, lists: usize) -> Value {
    let mut held: Vec<Vec<Value>> = vec![Vec::new(); 5];
    for list in 0..lists {
        if rng.below(2) == 0 {
            let mut any = false;
            for target in &mut held {
                if rng.below(2) == 0 {
                    target.push(json!({ "list": list }));
                    any = true;
                }
            }
            if !any {
                held[rng.below(5)].push(json!({ "list": list }));
            }
        } else {
            let mut order: Vec<usize> = (0..5).collect();
            for i in (1..5).rev() {
                order.swap(i, rng.below(i + 1));
            }
            let count = 2 + rng.below(2);
            for shard in 0..count {
                held[order[shard]].push(json!({ "list": list, "shard": [shard, count] }));
            }
        }
    }
    Value::Array(held.into_iter().enumerate().map(|(t, lists)| json!({ "slot": t + 1, "lists": lists })).collect())
}

/// Affinity plans against their oracle, one blocker with the same lists
/// and no affinity. Wherever the plan's capacity check passes, every load
/// gets the oracle's verdict.
#[test]
fn affinity_plans_match_the_one_blocker_oracle() {
    let urls: Vec<String> = (0..6)
        .map(|i| format!("https://h{i}.example/a.js"))
        .chain((0..6).flat_map(|i| ["a", "ok"].map(|file| format!("https://cdn.example/p{i}/{file}.js"))))
        .collect();
    let pages = ["https://site.example/", "https://h0.example/"];
    let (mut checked, mut blocked) = (0, 0);
    for seed in 1..=300u64 {
        let mut rng = Xorshift(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1);
        let (with, without) = random_lists(&mut rng);
        let targets = random_targets(&mut rng, with.len());
        let lists = |texts: &[String]| -> Value {
            Value::Array(texts.iter().enumerate().map(|(i, text)| json!({ "id": format!("list{i}"), "text": text })).collect())
        };
        let all: Value = Value::Array((0..with.len()).map(|i| json!({ "list": i })).collect());
        let oracle = Plan::new(request_with(lists(&without), json!([{ "slot": 1, "lists": all }]), 0));
        let oracle_blockers = compiled_blockers(&oracle, &[]);
        let oracle_rules = oracle_blockers[0].len();
        let zero = Plan::new(request_with(lists(&with), targets.clone(), 0));
        // The last two limits are small enough that the wide set splits.
        let limited: Vec<Plan> = [8, 9, 6].iter().map(|&twentieths| {
            let rules = (oracle_rules * twentieths / 20).max(1);
            Plan::new(request_with(lists(&with), targets.clone(), rules))
        }).collect();
        for plan in std::iter::once(&zero).chain(&limited) {
            if plan.check_capacity().is_err() {
                continue;
            }
            checked += 1;
            let plan_blockers = compiled_blockers(plan, &[]);
            for url in &urls {
                for page in pages {
                    for (resource, child) in [("script", false), ("document", true)] {
                        let got = judge(&plan_blockers, url, page, resource, child);
                        let want = judge(&oracle_blockers, url, page, resource, child);
                        blocked += want.blocked as usize;
                        assert_eq!(got, want, "seed {seed}: {url} on {page} as {resource} (child frame {child})\n{with:?}");
                    }
                }
            }
        }
    }
    assert!(checked >= 300 && blocked > 0, "{checked} plans checked, {blocked} blocked loads");
}

/// Mixed hostname and entity exclusions on a block and its exception
/// reach the blocks of both lists: every block is kept.
#[test]
fn mixed_exclusions_keep_every_block() {
    let excluded = json!({ "exclude": ["www.a.com", "google.*", "b.co.uk"] });
    let request: PlanRequest = serde_json::from_value(json!({
        "safari": [26, 0],
        "lists": [
            { "id": "seg", "text": "/one/\n/two/\n/three/\n/six/", "scope": excluded },
            { "id": "rest", "text": "/four/\n/five/\n@@/four/ok", "scope": excluded }
        ],
        "targets": [{ "slot": 1, "lists": [{ "list": 0 }, { "list": 1 }] }]
    }))
    .unwrap();
    let mut reference = request.clone();
    reference.limits.rules = 0;
    assert_eq!(union(&Plan::new(request.clone())), union(&Plan::new(reference)));
    let plan = Plan::new(request);
    let news = "https://news.example/";
    let excluded_pages = ["https://www.a.com/", "https://www.google.de/", "https://b.co.uk/"];
    for path in ["one", "two", "three", "four", "five", "six"] {
        let url = format!("https://cdn.example/{path}/a.js");
        assert!(verdict(&plan, &url, news, "script", false).blocked, "{path} on news");
        for page in excluded_pages {
            assert!(!verdict(&plan, &url, page, "script", false).blocked, "{path} on {page}");
        }
    }
    for page in [news, excluded_pages[0], excluded_pages[1], excluded_pages[2]] {
        assert!(!verdict(&plan, "https://cdn.example/four/ok.js", page, "script", false).blocked, "four/ok on {page}");
    }
}

/// An exception with mixed exclusions lifts its block everywhere except
/// on the sites it excludes, hostnames and entities alike.
#[test]
fn mixed_exclusion_exception_lifts_only_off_its_sites() {
    let exception = plan(
        json!([{ "id": "list", "text": "||t.example/ok.js$script\n@@||t.example/ok.js$script,domain=~a.example|~google.*" }]),
        json!([{ "slot": 1, "lists": [{ "list": 0 }] }]),
        json!({}),
    );
    let blocked = |page: &str| verdict(&exception, "https://t.example/ok.js", page, "script", false).blocked;
    assert!(!blocked("https://news.example/"));
    assert!(blocked("https://a.example/"));
    assert!(blocked("https://www.google.de/"));
    // A block with both kinds of exclusion carries the merged condition, and
    // an unconditioned exception still lifts it everywhere.
    let merged = plan(
        json!([{ "id": "list", "text": "||t.example/ok.js$script,domain=~a.example|~google.*\n@@||t.example/ok.js$script" }]),
        json!([{ "slot": 1, "lists": [{ "list": 0 }] }]),
        json!({}),
    );
    for page in ["https://news.example/", "https://a.example/", "https://www.google.de/"] {
        assert!(!verdict(&merged, "https://t.example/ok.js", page, "script", false).blocked, "{page}");
    }
}

/// With >= 500 network blocks across multiple targets, cosmetics isolate onto
/// one slot so network slots can use the `top-document` barrier and omit
/// `resource-type` without changing any verdict across page or subresource loads.
#[test]
fn cosmetic_isolation_and_top_doc_barrier_match_single_slot_oracle() {
    let mut lines = String::new();
    for i in 0..550 {
        lines.push_str(&format!("||ad{i}.example^\n"));
    }
    lines.push_str(concat!(
        "||strict.example^$document\n",
        "||genericdoc.example^$document\n",
        "@@||genericdoc.example^$genericblock\n",
        "||allblock.example^$all\n",
        "@@||strict.example^$document\n",
        "@@||ad0.example^\n",
        "||imp.example^$important\n",
        "@@||imp.example^\n",
        "##.generic-ad\n",
        "site.example##.specific-ad\n",
        "@@||site.example^$generichide\n",
        "@@||clean.example^$elemhide\n",
    ));
    for (safari, expected_rt) in [([18, 0], json!(["document"])), ([26, 0], json!(["top-document"]))] {
        let multi = Plan::new(
            serde_json::from_value(json!({
                "safari": safari,
                "lists": [{ "id": "big", "text": lines }],
                "targets": [
                    { "slot": 1, "lists": [{ "list": 0 }] },
                    { "slot": 2, "lists": [] }
                ]
            }))
            .unwrap(),
        );
        let oracle = Plan::new(
            serde_json::from_value(json!({
                "safari": safari,
                "lists": [{ "id": "big", "text": lines }],
                "targets": [{ "slot": 1, "lists": [{ "list": 0 }] }]
            }))
            .unwrap(),
        );
        let multi_blockers = compiled_blockers(&multi, &[]);
        let oracle_blockers = compiled_blockers(&oracle, &[]);
        // Verify barrier actually engaged on the network slot (slot 1 = index 0)
        // and cosmetics isolated onto slot 2 (= index 1).
        assert!(
            multi_blockers[0].iter().any(|r| r["action"]["type"] == "ignore-previous-rules"
                && r["trigger"]["resource-type"] == expected_rt
                && (safari[0] >= 26 || r["trigger"]["load-context"] == json!(["top-frame"]))),
            "expected top-document barrier on network slot for Safari {safari:?}"
        );
        assert!(
            !multi_blockers[0].iter().any(|r| r["action"]["type"] == "css-display-none"),
            "network slot with barrier must contain no cosmetic hides"
        );
        assert!(
            multi_blockers[1].iter().any(|r| r["action"]["type"] == "css-display-none"),
            "cosmetic slot must hold isolated cosmetic hides"
        );
        for (url, page, rtype, child_frame) in [
            ("https://ad1.example/a.js", "https://news.example/", "script", false),
            ("https://ad1.example/", "https://ad1.example/", "document", false),
            ("https://ad0.example/a.js", "https://news.example/", "script", false),
            ("https://strict.example/", "https://strict.example/", "document", false),
            ("https://allblock.example/", "https://allblock.example/", "document", false),
            ("https://allblock.example/a.js", "https://news.example/", "script", false),
            ("https://imp.example/a.js", "https://news.example/", "script", false),
            ("https://news.example/", "https://news.example/", "document", false),
            ("https://site.example/", "https://site.example/", "document", false),
            ("https://clean.example/", "https://clean.example/", "document", false),
        ] {
            let got = judge(&multi_blockers, url, page, rtype, child_frame);
            let want = judge(&oracle_blockers, url, page, rtype, child_frame);
            assert_eq!(got.blocked, want.blocked, "blocked mismatch for Safari {safari:?} ({url}, {page}, {rtype}, child={child_frame})");
            if rtype == "document" {
                assert_eq!(got.hidden, want.hidden, "hidden mismatch for Safari {safari:?} ({url}, {page}, {rtype}, child={child_frame})");
            }
        }
        // Untyped host blocks in barrier mode block child-frame iframes on both
        // Safari 18 and Safari 26 (matching uBO and Safari 26 single-slot behavior).
        assert!(
            judge(&multi_blockers, "https://ad1.example/embed", "https://news.example/", "document", true).blocked,
            "barrier mode must block child-frame iframe on Safari {safari:?}"
        );
        // `$genericblock` lifts matching generic `$document` blocks in the post-barrier phase.
        assert!(
            !judge(&multi_blockers, "https://genericdoc.example/", "https://genericdoc.example/", "document", false).blocked,
            "barrier mode $genericblock must lift generic $document block on Safari {safari:?}"
        );
    }
}

#[test]
fn webkit_accepts_combined_fixture() {
    let executable = std::path::Path::new("/tmp/research/bench/wk");
    if !executable.exists() {
        return;
    }
    let plan = plan(
        json!([{ "id":"list", "text":"||tracker.net^\nexample.com##.advert\n@@||allow.net^", "scope":{"exclude":["example.com", "shop.*"]}}]),
        json!([{"slot":1,"lists":[{"list":0}]}]),
        json!({}),
    );
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../target/apply-webkit-fixture.json");
    std::fs::write(
        &path,
        crate::webkit::to_json(&plan.compile_target(0, &[]).output.webkit),
    )
    .unwrap();
    let output = std::process::Command::new(executable)
        .arg(&path)
        .output()
        .unwrap();
    assert!(
        output.status.success() && String::from_utf8_lossy(&output.stdout).contains("ok"),
        "{} {}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}

/// The real lists in `WBE_BENCH_LISTS` (default /tmp/wbprof/container),
/// spread over five blockers as lists % 5. `"scoped"` adds site scopes and
/// a cosmetic scope; `"sharded"` splits every fourth list over two
/// blockers, so shards and cross-blocker duplicates are covered too.
fn real_lists_plan(config: &str, change: Option<&str>) -> Plan {
    let scoped = config == "scoped";
    let sharded = config == "sharded";
    let dir = std::env::var("WBE_BENCH_LISTS").unwrap_or("/tmp/wbprof/container".into());
    let mut paths: Vec<_> = std::fs::read_dir(&dir)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .filter(|path| {
            let name = path.file_name().unwrap().to_string_lossy();
            name.ends_with(".txt")
                && !name.starts_with("diff-baseline-")
                && !name.starts_with("temp_")
                && !name.ends_with(".advanced.txt")
        })
        .collect();
    paths.sort();
    // Built directly, not through JSON, which would copy every list's text.
    let lists: Vec<ListSpec> = paths
        .iter()
        .enumerate()
        .map(|(index, path)| {
            let scope = if scoped && index % 3 == 0 {
                SiteScope {
                    exclude: vec!["example.com".into(), "shop.*".into()],
                    only: None,
                }
            } else if scoped && index % 5 == 4 {
                SiteScope {
                    exclude: Vec::new(),
                    only: Some(vec!["news.example.com".into(), "example.*".into()]),
                }
            } else {
                SiteScope::default()
            };
            let name = path.file_name().unwrap().to_string_lossy().into_owned();
            // An apply after an edit: `change` names a list that gains a rule.
            let mut text = std::fs::read_to_string(path).unwrap();
            if change.is_some_and(|c| name.contains(c)) {
                text.push_str("\n||round.example^\n");
            }
            ListSpec {
                id: name,
                text,
                path: None,
                cache_key: None,
                trusted: false,
                scope,
                blocks: true,
            }
        })
        .collect();
    let mut blockers: Vec<Vec<TargetList>> = vec![Vec::new(); 5];
    for index in 0..lists.len() {
        let primary = index % 5;
        if sharded && index % 4 == 0 {
            blockers[primary].push(TargetList { list: index, shard: Some((0, 2)) });
            blockers[(primary + 1) % 5].push(TargetList { list: index, shard: Some((1, 2)) });
        } else {
            blockers[primary].push(TargetList { list: index, shard: None });
        }
    }
    let targets: Vec<TargetSpec> = blockers
        .into_iter()
        .enumerate()
        .map(|(slot, lists)| TargetSpec { slot: slot as u8 + 1, lists })
        .collect();
    let cosmetics = CosmeticScope {
        sites: SiteScope {
            exclude: if scoped { vec!["news.example.com".into()] } else { Vec::new() },
            only: None,
        },
        generic: true,
    };
    Plan::new(PlanRequest {
        safari: (18, 0),
        lists,
        targets,
        cosmetics,
        limits: Limits::default(),
        extras: Vec::new(),
        known_targets: Vec::new(),
        cache_pack_outputs_max_bytes: 0,
    })
}

/// Times an apply's phases: `Plan::new` (with the real lists read from
/// `WBE_BENCH_LISTS`), then each blocker's fingerprint and compile.
/// Run twice with WBE_BENCH_CHANGE to see an apply after one edit.
#[test]
#[ignore]
fn benchmark_real_lists() {
    let start = std::time::Instant::now();
    let _first = real_lists_plan("plain", None);
    println!("Plan::new (first apply) {:?}", start.elapsed());
    // WBE_BENCH_CHANGE=<name fragment> makes the second apply see one list edited.
    let change = std::env::var("WBE_BENCH_CHANGE").ok();
    let start = std::time::Instant::now();
    let plan = real_lists_plan("plain", change.as_deref());
    println!("Plan::new (next apply, change {change:?}) {:?}", start.elapsed());
    // WBE_BENCH_TARGET=n compiles only that blocker, to attribute peak memory.
    let only: Option<usize> = std::env::var("WBE_BENCH_TARGET").ok().and_then(|v| v.parse().ok());
    for target in (0..5).filter(|t| only.is_none_or(|o| o == *t)) {
        let start = std::time::Instant::now();
        plan.fingerprint(target, &[]);
        let fingerprint = start.elapsed();
        let start = std::time::Instant::now();
        let output = plan.compile_target(target, &[]);
        println!(
            "target {target}: fingerprint {fingerprint:?}, compile {:?}, {} rules",
            start.elapsed(),
            output.output.webkit.rules()
        );
    }
}

/// Writes every output of every blocker for the real lists, so a
/// refactor can be diffed byte for byte. Folder: `WBE_DUMP_DIR`.
#[test]
#[ignore]
fn dump_real_list_outputs() {
    let dir = std::path::PathBuf::from(
        std::env::var("WBE_DUMP_DIR").unwrap_or("/tmp/wbe-mem-baseline".into()),
    );
    std::fs::create_dir_all(&dir).unwrap();
    let extra = Extra {
        text: "example.com##.wbe-extra\n||extra-check.example^\n@@||extra-check.example/ok^$image\nexample.com##+js(set, wbe, 1)\n".into(),
        trusted: false,
        every_blocker: false,
    };
    let cases = [
        ("plain", "plain", Vec::new()),
        ("plain-extra", "plain", vec![extra]),
        ("scoped", "scoped", Vec::new()),
        ("sharded", "sharded", Vec::new()),
    ];
    for (name, config, extras) in cases {
        let plan = real_lists_plan(config, None);
        let mut fingerprints = String::new();
        for target in 0..plan.target_count() {
            let output = plan.compile_target(target, &extras);
            assert_eq!(output.fingerprint, plan.fingerprint(target, &extras));
            fingerprints += &format!("t{target} {}\n", output.fingerprint);
            let base = dir.join(format!("{name}-t{target}"));
            let write = |suffix: &str, text: String| {
                std::fs::write(format!("{}.{suffix}", base.display()), text).unwrap()
            };
            write("webkit.json", crate::webkit::to_json(&output.output.webkit));
            write(
                "runtime.json",
                serde_json::to_string(&output.output.runtime).unwrap(),
            );
            write("admitted.json", serde_json::to_string(&output.admitted).unwrap());
            write("stats.json", serde_json::to_string(&output.output.stats).unwrap());
        }
        std::fs::write(dir.join(format!("{name}-fingerprints.txt")), fingerprints).unwrap();
    }
}

#[test]
fn replicated_cache_populates_once_per_target_and_matches_unmodified() {
    let uncached_limits = Plan::new(PlanRequest {
        safari: (18, 0),
        lists: vec![
            ListSpec {
                id: "left".into(),
                text: "||ads.example^\n@@||shared.example^$script\nexample.com#@#.ad\n".into(),
                path: None,
                cache_key: None,
                trusted: false,
                scope: SiteScope::default(),
                blocks: true,
            },
            ListSpec {
                id: "right".into(),
                text: "||tracker.example^\n@@||other.example^$image\n".into(),
                path: None,
                cache_key: None,
                trusted: false,
                scope: SiteScope::default(),
                blocks: true,
            },
        ],
        targets: vec![
            TargetSpec { slot: 1, lists: vec![TargetList { list: 0, shard: None }] },
            TargetSpec { slot: 2, lists: vec![TargetList { list: 1, shard: None }] },
        ],
        cosmetics: CosmeticScope::default(),
        limits: Limits { rules: 0, bytes: 0 },
        extras: Vec::new(),
        known_targets: Vec::new(),
        cache_pack_outputs_max_bytes: 0,
    });
    assert!(uncached_limits.replicated_cache.iter().all(|slot| slot.get().is_none()));
    let fp0 = uncached_limits.fingerprint(0, &[]);
    assert!(uncached_limits.replicated_cache[0].get().is_some());
    assert!(uncached_limits.replicated_cache[1].get().is_none());
    let ptr0 = uncached_limits.replicated(0).as_ptr();
    assert_eq!(uncached_limits.compile_target(0, &[]).fingerprint, fp0);
    assert_eq!(uncached_limits.replicated(0).as_ptr(), ptr0);

    let plan = two_lists(
        "||ads.example^\n@@||shared.example^$script\nexample.com#@#.ad\n",
        "||tracker.example^\n@@||other.example^$image\n",
    );
    let fp0_before = plan.fingerprint(0, &[]);
    assert!(plan.replicated_cache[0].get().is_some());

    let ptr0 = plan.replicated(0).as_ptr();
    let compiled0 = plan.compile_target(0, &[]);
    assert_eq!(compiled0.fingerprint, fp0_before);
    assert_eq!(plan.replicated(0).as_ptr(), ptr0);

    assert!(plan.compile_unless(0, &[], Some(fp0_before)).is_none());
    assert_eq!(plan.replicated(0).as_ptr(), ptr0);

    // Concurrent multi-target compiles share the same cached slices cleanly.
    std::thread::scope(|scope| {
        let plan_ref = &plan;
        let h0 = scope.spawn(move || plan_ref.compile_target(0, &[]));
        let h1 = scope.spawn(move || plan_ref.compile_target(1, &[]));
        let o0 = h0.join().unwrap();
        let o1 = h1.join().unwrap();
        assert_eq!(o0.fingerprint, fp0_before);
        assert_eq!(o1.fingerprint, plan.fingerprint(1, &[]));
    });
    assert!(plan.replicated_cache.iter().all(|slot| slot.get().is_some()));
    assert_eq!(plan.replicated(0).as_ptr(), ptr0);
}

#[test]
fn zero_byte_limit_enforces_only_rule_budget() {
    let text = format!("||uncapped-bytes.example^\n{}", wide_text(0));
    let mut request = one_list_request(&text);
    request.limits = Limits { rules: share_of_rules(&request, 0.6), bytes: 0 };
    let plan = Plan::with_cache(request.clone(), &ParseCache::default());
    plan.check_capacity().expect("zero byte limit should allow rebalancing by rules alone");
    for t in 0..plan.target_count() {
        let compiled = plan.compile_target(t, &[]);
        assert!(compiled.output.webkit.as_str().len() > 0);
        plan.check_output(&compiled.output).expect("target output should fit rule-only budget");
    }

    request.limits = Limits { rules: 1, bytes: 0 };
    let too_small = Plan::with_cache(request, &ParseCache::default());
    let err = too_small.check_capacity().expect_err("rule limit must still reject overflow");
    assert!(!err.contains("0 bytes"), "rule-only capacity error should omit zero byte budget: {err}");
}
