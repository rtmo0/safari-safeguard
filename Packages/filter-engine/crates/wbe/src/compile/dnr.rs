//! Rules to `declarativeNetRequest` JSON for the Safe Guard web extension.
//!
//! WebKit translates DNR rules back to content-blocker rules and merges every
//! enabled ruleset, the dynamic rules and the session rules into one list
//! sorted by priority, highest first, where `allow` becomes
//! `ignore-following-rules` (`_WKWebExtensionDeclarativeNetRequestRule.mm`).
//! A tier's rules therefore get priority `PRIORITY_BASE + tier`: an exception
//! cancels the blocks of every lower tier, in this list or another one, as
//! `ignore-previous-rules` does in the compiled order.
//!
//! Cosmetic rules all go to the runtime engine, since DNR cannot hide
//! elements. The rules are not packed into `requestDomains`: WebKit turns a
//! request domain into `||domain` with no separator after it, which would also
//! match `domain.example`.

use super::{network, parse_list, Stats, Tier};
use crate::ast::{CosmeticBody, Rule};
use crate::webkit::{WkAction, WkLoadContext, WkLoadType, WkResourceType, WkRule};
use crate::{CompileOptions, ListInput};
use serde_json::{json, Map, Value};

/// Lowest filter priority. The extension's own rules (redirects,
/// removeparam, Global Privacy Control) stay below it, so their exceptions
/// never lift a filter block.
pub const PRIORITY_BASE: u32 = 20_000;
/// Priority of a whole-site allowlist entry, above every filter rule.
pub const ALLOWLIST_PRIORITY: u32 = 30_000;

pub struct DnrOutput {
    /// `[...]` of DNR rules, ids from 1.
    pub json: String,
    pub rules: usize,
    /// Normalized lines for `runtime::Engine`: every cosmetic rule, the page
    /// exceptions and the scriptlets.
    pub runtime: Vec<String>,
    pub stats: Stats,
}

/// Compiles `inputs` to DNR rules and runtime lines.
pub fn compile_dnr(inputs: &[ListInput], opts: &CompileOptions) -> DnrOutput {
    let mut stats = Stats::default();
    let mut network_rules = Vec::new();
    let mut runtime = Vec::new();
    for (list, input) in inputs.iter().enumerate() {
        for rule in parse_list(input.text, list as u32, input.trusted, &mut stats) {
            match rule {
                Rule::Network(r) => network_rules.push(*r),
                Rule::Cosmetic(r) => match &r.body {
                    CosmeticBody::Hide(selector) if !super::cosmetic::valid_selector(selector) => {
                        stats.drop("invalid cosmetic selector");
                    }
                    _ => runtime.push(r.raw),
                },
                Rule::Scriptlet(r) => runtime.push(r.raw),
            }
        }
    }
    // Untyped rules ahead of the barrier leave out `resource-type`, which in
    // DNR already means every type but `main_frame`.
    let use_barrier = opts.safari.at_least(15, 0) && network_rules.len() >= 8;
    let mut ctx = network::Context::default();
    network_rules.iter().for_each(|r| ctx.add(r));
    let unit = std::sync::Mutex::new(Some(network_rules));
    let (emitted, network_stats, page_exceptions) = network::compile_units(
        &ctx,
        1,
        |_| unit.lock().expect("unit lock").take().expect("one unit"),
        opts.safari,
        use_barrier,
    );
    stats.merge(&network_stats);
    runtime.extend(page_exceptions);
    stats.runtime_rules = runtime.len() as u64;

    let mut json = String::from("[");
    let mut rules = 0usize;
    for (tier, bytes) in emitted.into_tiered_json() {
        let Ok(rule) = serde_json::from_slice::<WkRule>(&bytes) else {
            stats.drop("dnr:unreadable");
            continue;
        };
        for mut converted in convert(tier, &rule, &mut stats) {
            rules += 1;
            converted.insert("id".into(), json!(rules));
            if rules > 1 {
                json.push(',');
            }
            json.push_str(&Value::Object(converted).to_string());
        }
    }
    json.push(']');
    stats.native_rules = rules as u64;
    DnrOutput { json, rules, runtime, stats }
}

/// The DNR rules for one compiled rule: none when DNR cannot express it
/// without blocking more than it did, several for a whole-page exception
/// over several pages.
fn convert(tier: Tier, rule: &WkRule, stats: &mut Stats) -> Vec<Map<String, Value>> {
    if matches!(
        tier,
        Tier::GenericHide
            | Tier::GenericHideException
            | Tier::SpecificHide
            | Tier::ElemHideException
            | Tier::TopDocBarrier
    ) {
        return vec![];
    }
    let allow = match rule.action {
        WkAction::Block => false,
        WkAction::IgnorePreviousRules => true,
        WkAction::CssDisplayNone { .. } => return vec![],
    };
    let t = &rule.trigger;
    let priority = PRIORITY_BASE + tier as u32;

    // A page exception: every load on pages whose address matches.
    if allow
        && t.url_filter == ".*"
        && t.resource_type.is_none()
        && t.load_type.is_none()
        && t.load_context.is_none()
        && t.if_domain.is_none()
        && t.unless_domain.is_none()
        && t.unless_top_url.is_none()
    {
        if let Some(pages) = &t.if_top_url {
            return pages
                .iter()
                .filter(|regex| regex.is_ascii())
                .map(|regex| {
                    rule_object(
                        "allowAllRequests",
                        priority,
                        json!({"regexFilter": regex, "resourceTypes": ["main_frame"]}),
                    )
                })
                .collect();
        }
    }

    let mut condition = Map::new();
    if t.url_filter != ".*" {
        if !t.url_filter.is_ascii() {
            stats.drop("dnr:non-ascii url-filter");
            return vec![];
        }
        condition.insert("regexFilter".into(), json!(t.url_filter));
    }
    if t.url_filter_is_case_sensitive == Some(true) {
        condition.insert("isUrlFilterCaseSensitive".into(), json!(true));
    }

    let frames = match t.load_context.as_deref() {
        None => Frames::Any,
        Some(c) if c.contains(&WkLoadContext::TopFrame) && c.contains(&WkLoadContext::ChildFrame) => Frames::Any,
        Some(c) if c.contains(&WkLoadContext::ChildFrame) => Frames::Child,
        Some(_) => Frames::Top,
    };
    match resource_types(t.resource_type.as_deref(), frames) {
        Types::Untyped => {}
        Types::Typed(types) if types.is_empty() => return vec![],
        Types::Typed(types) => {
            condition.insert("resourceTypes".into(), json!(types));
        }
        // A frame condition on subresources: an exception without it only
        // grows, a block without it would grow too.
        Types::Inexpressible if allow => {
            if let Types::Typed(types) = resource_types(t.resource_type.as_deref(), Frames::Any) {
                condition.insert("resourceTypes".into(), json!(types));
            }
        }
        Types::Inexpressible => {
            stats.drop("dnr:load-context");
            return vec![];
        }
    }

    if let Some(load) = t.load_type.as_deref() {
        if load.len() == 1 {
            let party = match load[0] {
                WkLoadType::FirstParty => "firstParty",
                WkLoadType::ThirdParty => "thirdParty",
            };
            condition.insert("domainType".into(), json!(party));
        }
    }

    if let Some(domains) = &t.if_domain {
        condition.insert("domains".into(), json!(strip_stars(domains)));
    } else if let Some(domains) = &t.unless_domain {
        condition.insert("excludedDomains".into(), json!(strip_stars(domains)));
    } else if let Some(pages) = &t.if_top_url {
        let hosts: Vec<String> = pages.iter().filter_map(|p| top_url_host(p)).collect();
        // Dropping a page narrows the rule; with none left it would apply on
        // every page.
        if hosts.is_empty() {
            stats.drop("dnr:if-top-url");
            return vec![];
        }
        if hosts.len() < pages.len() {
            stats.drop("dnr:if-top-url entry");
        }
        condition.insert("domains".into(), json!(hosts));
    } else if let Some(pages) = &t.unless_top_url {
        let hosts: Vec<String> = pages.iter().filter_map(|p| top_url_host(p)).collect();
        // A block that skips fewer pages blocks more; an exception that skips
        // fewer pages only allows more.
        if hosts.len() < pages.len() && !allow {
            stats.drop("dnr:unless-top-url");
            return vec![];
        }
        if !hosts.is_empty() {
            condition.insert("excludedDomains".into(), json!(hosts));
        }
    }

    vec![rule_object(
        if allow { "allow" } else { "block" },
        priority,
        Value::Object(condition),
    )]
}

#[derive(Clone, Copy, PartialEq)]
enum Frames {
    Any,
    Top,
    Child,
}

enum Types {
    /// No `resourceTypes`: every type but `main_frame`, which is what an
    /// untyped rule ahead of the barrier covers.
    Untyped,
    Typed(Vec<&'static str>),
    /// `frames` limits a subresource type, which DNR cannot say.
    Inexpressible,
}

fn resource_types(types: Option<&[WkResourceType]>, frames: Frames) -> Types {
    let Some(types) = types else {
        return if frames == Frames::Any { Types::Untyped } else { Types::Inexpressible };
    };
    let mut out: Vec<&'static str> = Vec::new();
    let mut push = |t: &'static str| {
        if !out.contains(&t) {
            out.push(t);
        }
    };
    for ty in types {
        match ty {
            WkResourceType::Document => match frames {
                Frames::Any => {
                    push("main_frame");
                    push("sub_frame");
                }
                Frames::Top => push("main_frame"),
                Frames::Child => push("sub_frame"),
            },
            WkResourceType::TopDocument if frames != Frames::Child => push("main_frame"),
            WkResourceType::ChildDocument if frames != Frames::Top => push("sub_frame"),
            WkResourceType::TopDocument | WkResourceType::ChildDocument => {}
            _ if frames != Frames::Any => return Types::Inexpressible,
            WkResourceType::Image => push("image"),
            WkResourceType::StyleSheet => push("stylesheet"),
            WkResourceType::Script => push("script"),
            WkResourceType::Font => push("font"),
            WkResourceType::Raw => {
                push("xmlhttprequest");
                push("websocket");
                push("other");
            }
            WkResourceType::Media => push("media"),
            WkResourceType::Ping => push("ping"),
            WkResourceType::Fetch => push("xmlhttprequest"),
            WkResourceType::Websocket => push("websocket"),
            WkResourceType::Other => push("other"),
        }
    }
    Types::Typed(out)
}

fn rule_object(action: &str, priority: u32, condition: Value) -> Map<String, Value> {
    let mut rule = Map::new();
    rule.insert("priority".into(), json!(priority));
    rule.insert("action".into(), json!({ "type": action }));
    rule.insert("condition".into(), condition);
    rule
}

fn strip_stars(domains: &[String]) -> Vec<&str> {
    domains.iter().map(|d| d.strip_prefix('*').unwrap_or(d)).collect()
}

/// The host of a top-url regex `regex::push_host_top_url` wrote, or nil for
/// an entity or regex page.
fn top_url_host(regex: &str) -> Option<String> {
    let body = regex
        .strip_prefix(super::regex::HOST_START)
        .or_else(|| regex.strip_prefix(super::regex::EXACT_START))?
        .strip_suffix("[/:?#]")?;
    let mut host = String::with_capacity(body.len());
    let mut chars = body.chars();
    while let Some(c) = chars.next() {
        match c {
            '\\' => host.push(chars.next()?),
            'a'..='z' | '0'..='9' | '-' | '_' => host.push(c),
            _ => return None,
        }
    }
    (!host.is_empty()).then_some(host)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::webkit::SafariVersion;

    fn dnr(text: &str) -> (Vec<Value>, DnrOutput) {
        let out = compile_dnr(
            &[ListInput { text, trusted: false }],
            &CompileOptions { safari: SafariVersion::new(18, 0) },
        );
        let rules: Vec<Value> = serde_json::from_str(&out.json).expect("valid DNR JSON");
        (rules, out)
    }

    fn condition(rule: &Value) -> &Map<String, Value> {
        rule["condition"].as_object().expect("condition object")
    }

    #[test]
    fn ids_are_sequential_from_one_and_count_matches() {
        let (rules, out) = dnr("||ads.example^\n||track.example^$script\n@@||ads.example/ok^\n");
        assert_eq!(rules.len(), out.rules);
        assert_eq!(out.stats.native_rules as usize, out.rules);
        for (i, rule) in rules.iter().enumerate() {
            assert_eq!(rule["id"], json!(i + 1));
        }
    }

    #[test]
    fn block_and_exception_actions_and_priority_band() {
        let (rules, _) = dnr("||ads.example^\n@@||ads.example/ok^\n");
        let actions: Vec<&str> = rules.iter().map(|r| r["action"]["type"].as_str().unwrap()).collect();
        assert!(actions.contains(&"block"));
        assert!(actions.contains(&"allow"));
        for r in &rules {
            let p = r["priority"].as_u64().unwrap() as u32;
            assert!((PRIORITY_BASE..ALLOWLIST_PRIORITY).contains(&p), "priority {p}");
        }
        let block = rules.iter().find(|r| r["action"]["type"] == "block").unwrap();
        let allow = rules.iter().find(|r| r["action"]["type"] == "allow").unwrap();
        assert!(allow["priority"].as_u64() > block["priority"].as_u64(), "exception outranks block");
    }

    #[test]
    fn resource_types_and_party_map_to_dnr() {
        let (rules, _) = dnr("||cdn.example^$script,third-party\n");
        let c = condition(&rules[0]);
        assert_eq!(c["resourceTypes"], json!(["script"]));
        assert_eq!(c["domainType"], json!("thirdParty"));
    }

    #[test]
    fn domain_option_becomes_domains_or_excluded_domains() {
        let (rules, _) = dnr("||x.example^$domain=site.example\n||y.example^$domain=~other.example\n");
        assert!(rules.iter().any(|r| condition(r).get("domains") == Some(&json!(["site.example"]))));
        assert!(rules.iter().any(|r| condition(r).get("excludedDomains") == Some(&json!(["other.example"]))));
    }

    #[test]
    fn cosmetic_and_scriptlet_rules_go_to_runtime() {
        let (rules, out) = dnr("example.com##.banner\n##.ad\nexample.com##+js(nobab)\n");
        assert!(rules.is_empty(), "DNR cannot hide elements");
        assert_eq!(out.runtime.len(), 3);
        assert_eq!(out.stats.runtime_rules, 3);
    }

    #[test]
    fn invalid_selector_is_dropped_not_sent_to_runtime() {
        let (_, out) = dnr("example.com##div[\n");
        assert!(out.runtime.is_empty());
    }

    #[test]
    fn empty_input_is_an_empty_array() {
        let (rules, out) = dnr("");
        assert!(rules.is_empty());
        assert_eq!(out.json, "[]");
    }

    #[test]
    fn resource_type_mapping() {
        let Types::Typed(t) = resource_types(Some(&[WkResourceType::Raw]), Frames::Any) else { panic!() };
        assert_eq!(t, vec!["xmlhttprequest", "websocket", "other"]);
        let Types::Typed(t) = resource_types(Some(&[WkResourceType::Document]), Frames::Child) else { panic!() };
        assert_eq!(t, vec!["sub_frame"]);
        assert!(matches!(resource_types(Some(&[WkResourceType::Image]), Frames::Top), Types::Inexpressible));
        assert!(matches!(resource_types(None, Frames::Any), Types::Untyped));
        assert!(matches!(resource_types(None, Frames::Child), Types::Inexpressible));
    }

    #[test]
    fn top_url_host_parses_only_host_regexes() {
        let host = format!("{}ads\\.example[/:?#]", super::super::regex::HOST_START);
        assert_eq!(top_url_host(&host).as_deref(), Some("ads.example"));
        assert_eq!(top_url_host("^https?://.*evil"), None);
        let bad = format!("{}a.b[/:?#]", super::super::regex::HOST_START);
        assert_eq!(top_url_host(&bad), None, "unescaped dot is a regex, not a host");
    }

    #[test]
    fn strip_stars_removes_leading_wildcard() {
        assert_eq!(strip_stars(&["*sub.example".into(), "plain.example".into()]), vec!["sub.example", "plain.example"]);
    }
}
