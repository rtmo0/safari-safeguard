//! uBO network rules to WebKit rules.
//!
//! Blocks are dropped when a condition cannot be expressed, so they never
//! block more than uBO does. Exceptions drop the condition instead, which
//! makes them wider and can only under-block. Each rule's tier follows
//! `compile/mod.rs`; exceptions use ignore-previous-rules.

use super::regex::{apart, domain_top_url, host_top_url, split_negative_lookahead, url_filter};
use super::prune::{domain_host, if_page, unless_page, Page, Shape};
use super::{DomainSpan, Emitted, Entry, Stats, Tier};
use crate::ast::{
    DomainList, DomainMatcher, ExceptionScope, NetworkAction, NetworkRule, Party, Pattern,
    PatternKind, ResourceTypes, SourceRef,
};
use crate::webkit::{SafariVersion, WkLoadContext, WkLoadType, WkResourceType};
use rustc_hash::{FxHashMap, FxHasher};
use std::collections::hash_map::Entry as MapEntry;
use std::hash::Hasher;

/// uBO's default for a rule without `$type`: every type except the main
/// document, popups and inline resources (static-net-filtering.js,
/// `typeNameToTypeValue`).
const DEFAULT_TYPES: ResourceTypes = ResourceTypes::all().difference(
    ResourceTypes::DOC
        .union(ResourceTypes::POPUP)
        .union(ResourceTypes::POPUNDER)
        .union(ResourceTypes::INLINE_SCRIPT)
        .union(ResourceTypes::INLINE_FONT),
);

/// What a blocker's network rules need from the whole set before any of them
/// compiles: the `$badfilter` rules that cancel identical filters and the
/// `$genericblock` page hosts.
#[derive(Default)]
pub(crate) struct Context {
    /// `$badfilter` rules by pattern body.
    bad: FxHashMap<String, Vec<Bad>>,
    /// The pages of `$genericblock` exceptions (`genericblock_host`).
    generic_pages: Vec<String>,
}

/// A `$badfilter` rule with the shapes `surviving` compares, made once.
struct Bad {
    types: ResourceTypes,
    include: Vec<DomainMatcher>,
    shape: NetworkRule,
    /// The shape for a "just origin" filter, when the rule is one.
    origin_shape: Option<NetworkRule>,
}

impl Context {
    pub(crate) fn add(&mut self, rule: &NetworkRule) {
        self.generic_pages.extend(genericblock_host(rule));
        if rule.badfilter {
            let bad = Bad {
                types: rule.types,
                include: rule.from.include.clone(),
                shape: shape(rule, false),
                origin_shape: just_origin(rule).then(|| shape(rule, true)),
            };
            self.bad.entry(rule.pattern.body.clone()).or_default().push(bad);
        }
    }

    /// Whether `add` retains anything from `rule`.
    pub(crate) fn holds(rule: &NetworkRule) -> bool {
        rule.badfilter || genericblock_host(rule).is_some()
    }

    /// Whether a `$genericblock` exception covers pages of `domain`.
    fn generic_page(&self, domain: &DomainMatcher) -> bool {
        let DomainMatcher::Hostname(host) = domain else {
            return !self.generic_pages.is_empty();
        };
        self.generic_pages
            .iter()
            .any(|page| crate::host_within(host, page) || crate::host_within(page, host))
    }

    pub(crate) fn merge(&mut self, other: Context) {
        self.generic_pages.extend(other.generic_pages);
        for (body, bad) in other.bad {
            self.bad.entry(body).or_default().extend(bad);
        }
    }
}

/// The host of a `$genericblock` exception Safari can represent: one
/// ignore-previous-rules on that host's pages, between the generic and the
/// specific blocks.
fn genericblock_host(r: &NetworkRule) -> Option<String> {
    (r.exception && r.scope.contains(ExceptionScope::GENERICBLOCK) && r.types.is_empty()
        && r.negated_types.is_empty() && r.from.is_empty() && r.to.is_empty()
        && r.party == Party::Any && r.method.include.is_empty() && r.method.exclude.is_empty()
        && r.runtime_only_options.is_empty() && matches!(r.action, NetworkAction::Block))
        .then(|| host_only(&r.pattern)).flatten()
}

/// Compiles one network rule of a blocker whose `ctx` covers every rule.
/// A dropped rule records its reason in `stats`.
#[cfg(test)]
pub(crate) fn emit_rule(
    ctx: &Context,
    safari: SafariVersion,
    rule: NetworkRule,
    out: &mut Emitted,
    stats: &mut Stats,
) {
    for rule in surviving(ctx, rule) {
        if let Err(reason) = compile_rule(&rule, safari, ctx, out, None, false) {
            stats.drop(&reason);
        }
    }
}

/// uBO's network types: a filter with all of them is stored typeless.
const NETWORK_TYPES: ResourceTypes = ResourceTypes::SCRIPT
    .union(ResourceTypes::IMAGE)
    .union(ResourceTypes::CSS)
    .union(ResourceTypes::OBJECT)
    .union(ResourceTypes::XHR)
    .union(ResourceTypes::FRAME)
    .union(ResourceTypes::FONT)
    .union(ResourceTypes::MEDIA)
    .union(ResourceTypes::PING)
    .union(ResourceTypes::WEBSOCKET)
    .union(ResourceTypes::OTHER);

/// What `$badfilter` leaves of `rule`. uBO stores a filter as one entry per
/// type, a typeless one standing for every network type, and a
/// `*$domain=a|b` filter as one per page hostname; a badfilter removes the
/// entries identical to its own (static-net-filtering.js,
/// `compileToAtomicFilter` and `freeze`).
pub(crate) fn surviving(ctx: &Context, rule: NetworkRule) -> Vec<NetworkRule> {
    if rule.badfilter {
        return Vec::new();
    }
    let Some(bad) = ctx.bad.get(rule.pattern.body.as_str()) else {
        return vec![rule];
    };
    // (typeless entry, typed entries) of a type set.
    let split = |t: ResourceTypes| match t {
        t if t.is_empty() => (true, t),
        t if t.contains(NETWORK_TYPES) => (true, t.difference(NETWORK_TYPES)),
        t => (false, t),
    };
    let by_origin = just_origin(&rule);
    let key = shape(&rule, by_origin);
    let origins: Vec<Option<&DomainMatcher>> = if by_origin {
        rule.from.include.iter().map(Some).collect()
    } else {
        vec![None]
    };
    let mut left = vec![split(rule.types); origins.len()];
    let same = |b: &&Bad| match by_origin {
        true => b.origin_shape.as_ref() == Some(&key),
        false => b.shape == key,
    };
    for bad in bad.iter().filter(same) {
        let (typeless, typed) = split(bad.types);
        for (origin, left) in origins.iter().zip(&mut left) {
            if origin.is_none_or(|o| bad.include.contains(o)) {
                left.0 &= !typeless;
                left.1.remove(typed);
            }
        }
    }
    if left.iter().all(|&l| l == split(rule.types)) {
        return vec![rule];
    }
    let network = if rule.types.is_empty() { ResourceTypes::empty() } else { NETWORK_TYPES };
    origins
        .into_iter()
        .zip(left)
        .filter(|(_, (typeless, typed))| *typeless || !typed.is_empty())
        .map(|(origin, (typeless, typed))| {
            let mut r = rule.clone();
            r.types = if typeless { network.union(typed) } else { typed };
            if let Some(origin) = origin {
                r.from.include = vec![origin.clone()];
            }
            r
        })
        .collect()
}

/// uBO's "just origin" filter, `*$domain=a|b` with no other option, which it
/// stores once per page hostname.
fn just_origin(r: &NetworkRule) -> bool {
    r.pattern.is_match_all()
        && !r.from.include.is_empty()
        && r.from.exclude.is_empty()
        && !r.from.include.iter().any(|d| matches!(d, DomainMatcher::Regex(_)))
        && r.to.is_empty()
        && r.denyallow.is_empty()
        && r.method.include.is_empty()
        && r.method.exclude.is_empty()
        && r.runtime_only_options.is_empty()
        && r.negated_types.is_empty()
        && !r.important
        && !matches!(r.party, Party::StrictFirst | Party::StrictThird)
        && matches!(r.action, NetworkAction::Block)
}

/// What `$badfilter` compares of a rule: no provenance, flag or types, and
/// for a "just origin" filter (`by_origin`) no page hostnames.
fn shape(r: &NetworkRule, by_origin: bool) -> NetworkRule {
    let mut r = r.clone();
    r.source = SourceRef::default();
    r.raw.clear();
    r.badfilter = false;
    r.types = ResourceTypes::empty();
    if by_origin {
        r.from.include.clear();
    }
    r
}

/// `tier` overrides the tier the rule's own flags pick.
fn compile_rule(
    r: &NetworkRule,
    v: SafariVersion,
    ctx: &Context,
    out: &mut Emitted,
    tier: Option<Tier>,
    use_barrier: bool,
) -> Result<(), String> {
    match &r.action {
        NetworkAction::Block
        | NetworkAction::Redirect {
            rule_only: false, ..
        } => {}
        NetworkAction::Redirect {
            rule_only: true, ..
        } => {
            return Err("dnr:redirect-rule".into());
        }
        NetworkAction::RemoveParam(_) => return Err("dnr:removeparam".into()),
        NetworkAction::Csp(_) => return Err("dnr:csp".into()),
        NetworkAction::Permissions(_) => return Err("dnr:permissions".into()),
        NetworkAction::Other { option, .. } => return Err(format!("dnr:{option}")),
    }
    if !r.scope.is_empty() {
        if !r.exception {
            return Err("dnr:scope-on-block".into());
        }
        // uBO stores the page options as types beside the request types, so
        // `@@...$elemhide,script` also allows the scripts it matches. The
        // page exception already covers `$document`'s own request.
        let types = r.types.difference(ResourceTypes::DOC);
        let page = compile_scope(r, v, out, use_barrier);
        if !types.is_empty() {
            let requests = NetworkRule { scope: ExceptionScope::empty(), types, ..r.clone() };
            compile_rule(&requests, v, ctx, out, tier, use_barrier)?;
        }
        return page;
    }
    let exception = r.exception;
    // `@@...$cname` only exempts a request from CNAME uncloaking; it never
    // allows one (static-net-filtering.js), so it has nothing to lift here.
    if exception && r.runtime_only_options.iter().any(|o| o == "cname") {
        return Err("dnr:cname-exception".into());
    }
    if r.runtime_only_options.iter().any(|o| o.starts_with("responseheader=")) {
        return Err("response header matching: Safari DNR does not support responseHeaders conditions".into());
    }
    if !exception && !r.runtime_only_options.is_empty() {
        return Err("dnr:runtime-option".into());
    }
    if !exception && (!r.method.include.is_empty() || !r.method.exclude.is_empty()) {
        return Err("dnr:method".into());
    }
    if !exception && !r.denyallow.is_empty() {
        return compile_denyallow(r, v, ctx, out, use_barrier);
    }
    if !exception
        && tier.is_none()
        && r.pattern.kind == PatternKind::Regex
        && r.to.is_empty()
        && url_filter(&r.pattern).is_none()
    {
        if let Some((block_body, allow_body)) = split_negative_lookahead(&r.pattern.body) {
            return compile_negative_lookahead(r, block_body, allow_body, v, ctx, out, use_barrier);
        }
    }
    let party = party(r.party, exception)?;
    let urls = urls(r, exception)?;
    let conds = domain_conds(&r.from, v, exception)?;
    let types = effective_types(r);
    let host_only_rule = host_only(&r.pattern).is_some();
    let bare_host_default = r.types.is_empty() && r.negated_types.is_empty() && host_only_rule;

    let (ignore, default) = if exception {
        (true, if r.important { Tier::ImportantException } else { Tier::Exception })
    } else if r.important {
        (false, Tier::ImportantBlock)
    } else if r.from.include.is_empty() {
        (false, Tier::GenericBlock)
    } else {
        (false, Tier::Block)
    };
    let tier = tier.unwrap_or(default);
    // A bare block of a host covers narrower blocks whose pattern starts at
    // that host or a subdomain, provided it covers at least their resource types.
    let anchor = split_host(&r.pattern)
        .filter(|(_, rest)| !exception && r.to.is_empty() && rest.starts_with(['^', '/', ':', '?']))
        .map(|(host, _)| host);
    let unconstrained_base = host_only_rule && !r.match_case && conds.iter().all(Option::is_none);
    let unconstrained = unconstrained_base && party.is_none();
    let is_third_party = party == Some(WkLoadType::ThirdParty);
    let bare_third_party_base = unconstrained_base && is_third_party;

    if use_barrier {
        let has_doc = types.contains(ResourceTypes::DOC);
        let sub_types = types.difference(ResourceTypes::DOC);
        let covers_default = sub_types.contains(DEFAULT_TYPES);
        let mut emitted_any = false;

        // Phase 1: non-top-document part. Default/untyped rules omit
        // `resource-type` completely and rely on the single `TopDocBarrier`
        // rule to prevent top-level navigation blocking.
        if !sub_types.is_empty() {
            if covers_default {
                emitted_any = true;
                if !ignore {
                    out.used_barrier = true;
                }
                let bare_default = unconstrained;
                let bare_3p = bare_third_party_base;
                for url in &urls {
                    for cond in &conds {
                        if let Some(host) = &anchor {
                            out.anchored.push(Anchored {
                                entry: out.entries.len(),
                                host: host.as_str().into(),
                                bare_all: false,
                                bare_default,
                                bare_third_party: bare_3p,
                                is_third_party,
                                top_doc_phase: false,
                                needs_all_to_subsume: false,
                            });
                        }
                        emit(
                            out,
                            tier,
                            &Trigger {
                                url,
                                case_sensitive: r.match_case,
                                types: None,
                                load_type: party,
                                load_context: None,
                                cond: cond.as_ref(),
                            },
                            ignore,
                            v,
                        );
                    }
                }
            } else {
                let sub_triggers = type_triggers(sub_types, v);
                if !sub_triggers.is_empty() {
                    emitted_any = true;
                    for url in &urls {
                        for (t_slice, context) in sub_triggers.iter() {
                            for cond in &conds {
                                if let Some(host) = &anchor {
                                    out.anchored.push(Anchored {
                                        entry: out.entries.len(),
                                        host: host.as_str().into(),
                                        bare_all: false,
                                        bare_default: false,
                                        bare_third_party: false,
                                        is_third_party,
                                        top_doc_phase: false,
                                        needs_all_to_subsume: false,
                                    });
                                }
                                emit(
                                    out,
                                    tier,
                                    &Trigger {
                                        url,
                                        case_sensitive: r.match_case,
                                        types: Some(t_slice),
                                        load_type: party,
                                        load_context: context,
                                        cond: cond.as_ref(),
                                    },
                                    ignore,
                                    v,
                                );
                            }
                        }
                    }
                }
            }
        }

        // Phase 3: explicit `$document` / `$all` top-document rules sit after
        // the barrier so they still block top-level navigation.
        if has_doc {
            emitted_any = true;
            let top_tier = tier.top_doc();
            let (doc_types, doc_context): (&[WkResourceType], Option<WkLoadContext>) =
                if v.at_least(26, 0) {
                    (&[WkResourceType::TopDocument], None)
                } else {
                    (&[WkResourceType::Document], Some(WkLoadContext::TopFrame))
                };
            for url in &urls {
                for cond in &conds {
                    if let Some(host) = &anchor {
                        out.anchored.push(Anchored {
                            entry: out.entries.len(),
                            host: host.as_str().into(),
                            bare_all: unconstrained,
                            bare_default: false,
                            bare_third_party: bare_third_party_base,
                            is_third_party,
                            top_doc_phase: true,
                            needs_all_to_subsume: true,
                        });
                    }
                    emit(
                        out,
                        top_tier,
                        &Trigger {
                            url,
                            case_sensitive: r.match_case,
                            types: Some(doc_types),
                            load_type: party,
                            load_context: doc_context,
                            cond: cond.as_ref(),
                        },
                        ignore,
                        v,
                    );
                }
            }
        }

        if !emitted_any {
            return if exception {
                Ok(())
            } else {
                Err(type_drop_reason(types, v))
            };
        }
        return Ok(());
    }

    // Non-barrier path (slots carrying `css-display-none`, Safari < 15, or tiny rule sets):
    // untyped `||host^` rules never target top-level `document` navigation (#1234),
    // while still blocking child-frame documents on Safari 15+.
    let triggers = type_triggers(types, v);
    if triggers.is_empty() {
        // An exception without a type WebKit can match cancels nothing.
        return if exception {
            Ok(())
        } else {
            Err(type_drop_reason(types, v))
        };
    }
    let bare_all = unconstrained && types.contains(ResourceTypes::DOC | NETWORK_TYPES);
    let bare_default = bare_host_default && unconstrained;
    let bare_3p = bare_third_party_base && types.contains(DEFAULT_TYPES);
    for url in &urls {
        for (t_slice, context) in triggers.iter() {
            let needs_all_to_subsume = t_slice.contains(&WkResourceType::Document)
                || t_slice.contains(&WkResourceType::TopDocument)
                || (!v.at_least(26, 0) && t_slice.contains(&WkResourceType::ChildDocument));
            for cond in &conds {
                if let Some(host) = &anchor {
                    out.anchored.push(Anchored {
                        entry: out.entries.len(),
                        host: host.as_str().into(),
                        bare_all,
                        bare_default,
                        bare_third_party: bare_3p && !needs_all_to_subsume,
                        is_third_party,
                        top_doc_phase: false,
                        needs_all_to_subsume,
                    });
                }
                emit(
                    out,
                    tier,
                    &Trigger {
                        url,
                        case_sensitive: r.match_case,
                        types: (!t_slice.is_empty()).then_some(t_slice),
                        load_type: party,
                        load_context: context,
                        cond: cond.as_ref(),
                    },
                    ignore,
                    v,
                );
            }
        }
    }
    Ok(())
}

/// uBO blocks what the rule matches except requests to the `$denyallow`
/// hosts. For a match-all rule scoped to pages that is the block plus one
/// exception per allowed host under the same options. The block and its
/// exclusions go ahead of every other block, and an important block's ahead
/// of every other important block: an exclusion there lifts this block and
/// no other, and it cannot follow the block without lifting those between.
/// A `$genericblock` exception would then lift the block on its pages, which
/// uBO's does not for a rule naming pages, so on such pages the block stays
/// in the ordinary tiers, where its exclusions also lift other rules' blocks
/// of those hosts (under-blocking). With a pattern the exclusions would lift
/// more, so only match-all rules expand.
fn compile_denyallow(
    r: &NetworkRule,
    v: SafariVersion,
    ctx: &Context,
    out: &mut Emitted,
    use_barrier: bool,
) -> Result<(), String> {
    if !r.pattern.is_match_all() || r.from.include.is_empty() {
        return Err("dnr:denyallow".into());
    }
    let (block_tier, allow_tier) = if r.important {
        (Tier::ImportantDenyallowBlock, Tier::ImportantDenyallowException)
    } else if r.from.include.iter().any(|d| ctx.generic_page(d)) {
        (Tier::Block, Tier::Exception)
    } else {
        (Tier::DenyallowBlock, Tier::DenyallowException)
    };
    let block = NetworkRule {
        denyallow: Vec::new(),
        ..r.clone()
    };
    let arena = out.arena();
    let mark = (out.arenas[arena].len(), out.entries.len());
    let result = compile_rule(&block, v, ctx, out, Some(block_tier), use_barrier).and_then(|()| {
        r.denyallow.iter().try_for_each(|host| {
            let allow = NetworkRule {
                exception: true,
                important: false,
                pattern: Pattern {
                    kind: PatternKind::Hostname,
                    body: format!("{host}^"),
                    right_anchored: false,
                },
                ..block.clone()
            };
            compile_rule(&allow, v, ctx, out, Some(allow_tier), use_barrier)
        })
    });
    if result.is_err() {
        // The block was emitted before a failing exception: drop it too.
        out.arenas[arena].truncate(mark.0);
        out.entries.truncate(mark.1);
        out.anchored.retain(|a| a.entry < mark.1);
    }
    result
}

/// Splits a block regex `prefix(?!exclude)suffix` that WebKit cannot express
/// directly into a block (`prefix + suffix`) and an exception (`prefix +
/// (?:exclude)`) under the same options. Placed in the denyallow tiers so the
/// exception lifts only this block rather than ordinary blocks after it.
fn compile_negative_lookahead(
    r: &NetworkRule,
    block_body: String,
    allow_body: String,
    v: SafariVersion,
    ctx: &Context,
    out: &mut Emitted,
    use_barrier: bool,
) -> Result<(), String> {
    let block = NetworkRule {
        pattern: Pattern {
            kind: PatternKind::Regex,
            body: block_body,
            right_anchored: false,
        },
        ..r.clone()
    };
    let allow = NetworkRule {
        exception: true,
        important: false,
        pattern: Pattern {
            kind: PatternKind::Regex,
            body: allow_body,
            right_anchored: false,
        },
        ..r.clone()
    };
    // Both halves must translate; letting `allow` fall back to `.*` would
    // cancel the block everywhere.
    if url_filter(&block.pattern).is_none() || url_filter(&allow.pattern).is_none() {
        return Err("dnr:url-filter".into());
    }
    let (block_tier, allow_tier) = if r.important {
        (Tier::ImportantDenyallowBlock, Tier::ImportantDenyallowException)
    } else if r.from.include.iter().any(|d| ctx.generic_page(d)) {
        (Tier::Block, Tier::Exception)
    } else {
        (Tier::DenyallowBlock, Tier::DenyallowException)
    };
    let arena = out.arena();
    let mark = (out.arenas[arena].len(), out.entries.len());
    let result = compile_rule(&block, v, ctx, out, Some(block_tier), use_barrier)
        .and_then(|()| compile_rule(&allow, v, ctx, out, Some(allow_tier), use_barrier));
    if result.is_err() {
        out.arenas[arena].truncate(mark.0);
        out.entries.truncate(mark.1);
        out.anchored.retain(|a| a.entry < mark.1);
    }
    result
}

/// `@@...$document`, `$generichide`, `$elemhide`, `$specifichide`: one
/// ignore-previous-rules over every type, conditioned on the page URL.
/// `$specifichide` is widened to `$elemhide`, which also cancels generic
/// hides.
fn compile_scope(
    r: &NetworkRule,
    v: SafariVersion,
    out: &mut Emitted,
    use_barrier: bool,
) -> Result<(), String> {
    let generic = r.scope.contains(ExceptionScope::GENERICBLOCK);
    if let Some(host) = genericblock_host(r).filter(|_| generic) {
        let cond = Cond::IfDomain(vec![format!("*{host}")]);
        if use_barrier {
            // Cosmetic-free barrier blocker: omitting `resource-type` saves bytes
            // and covers subframes without touching hides, while the post-barrier
            // tier lifts matching generic `$document` blocks.
            emit(
                out,
                Tier::GenericBlockException,
                &Trigger {
                    url: ".*",
                    case_sensitive: false,
                    types: None,
                    load_type: None,
                    load_context: None,
                    cond: Some(&cond),
                },
                true,
                v,
            );
            let (doc_types, doc_context): (&[WkResourceType], Option<WkLoadContext>) =
                if v.at_least(26, 0) {
                    (&[WkResourceType::TopDocument], None)
                } else {
                    (&[WkResourceType::Document], Some(WkLoadContext::TopFrame))
                };
            emit(
                out,
                Tier::TopDocGenericBlockException,
                &Trigger {
                    url: ".*",
                    case_sensitive: false,
                    types: Some(doc_types),
                    load_type: None,
                    load_context: doc_context,
                    cond: Some(&cond),
                },
                true,
                v,
            );
        } else {
            for (types, context) in type_triggers(DEFAULT_TYPES.difference(ResourceTypes::FRAME), v).iter() {
                emit(
                    out,
                    Tier::GenericBlockException,
                    &Trigger {
                        url: ".*",
                        case_sensitive: false,
                        types: Some(types),
                        load_type: None,
                        load_context: context,
                        cond: Some(&cond),
                    },
                    true,
                    v,
                );
            }
        }
    }
    let remaining = r.scope.difference(ExceptionScope::GENERICBLOCK);
    let tier = if remaining.contains(ExceptionScope::DOC) {
        Tier::DocumentException
    } else if remaining.intersects(ExceptionScope::EHIDE | ExceptionScope::SHIDE) {
        Tier::ElemHideException
    } else if remaining.contains(ExceptionScope::GHIDE) {
        Tier::GenericHideException
    } else {
        return if generic && genericblock_host(r).is_some() { Ok(()) } else {
            Err("genericblock: only unconstrained hostname page exceptions can be represented without canceling cosmetics".into())
        };
    };
    // The pattern's host part, `||host^` or a `||label.` prefix, if that is
    // all it has. Excluded page domains are dropped, which widens the
    // exception as `domain_conds` does.
    let host = (r.pattern.kind == PatternKind::Hostname && !r.pattern.right_anchored)
        .then(|| r.pattern.body.strip_suffix('^').unwrap_or(&r.pattern.body).to_ascii_lowercase())
        .filter(|h| !h.is_empty() && h.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'.'));
    let hostnames: Option<Vec<&str>> = r.from.include.iter()
        .map(|d| match d { DomainMatcher::Hostname(h) => Some(h.as_str()), _ => None })
        .collect();
    let conds = match (host, hostnames) {
        _ if r.pattern.is_match_all() => domain_conds(&r.from, v, true)?,
        _ if r.from.include.is_empty() => vec![page_cond(&r.pattern, v)],
        (Some(host), Some(hostnames)) => {
            let domains: Vec<_> = hostnames
                .into_iter()
                .filter_map(|d| {
                    if crate::host_labels(d).any(|s| s == host || host.ends_with('.') && s.starts_with(&host)) {
                        Some(format!("*{d}"))
                    } else {
                        crate::host_labels(&host).skip(1).any(|s| s == d).then(|| format!("*{host}"))
                    }
                })
                .collect();
            if domains.is_empty() {
                return Ok(());
            }
            vec![Some(Cond::IfDomain(domains))]
        }
        // A path pattern with page domains: either alone would hand the
        // exception to far more pages, such as every google.* page for
        // EasyList's `@@http://adsense.google.$document,domain=google.*`.
        _ => return Err("dnr:scope-domain-intersection".into()),
    };
    // Every load of the page, not only its document: WebKit applies a hide
    // that matches any load to the page (a script or image load would bring
    // generic hides back). Hide exceptions come before every network rule
    // (`into_webkit`), so they cancel nothing but hides.
    for cond in conds {
        emit(
            out,
            tier,
            &Trigger {
                url: ".*",
                case_sensitive: false,
                types: None,
                load_type: None,
                load_context: None,
                cond: cond.as_ref(),
            },
            true,
            v,
        );
    }
    Ok(())
}

/// The page condition of a scope exception: a host-only pattern becomes
/// if-domain, anything else if-top-url. `None` means no condition, which
/// widens the exception.
fn page_cond(p: &Pattern, v: SafariVersion) -> Option<Cond> {
    if p.is_match_all() {
        return None;
    }
    if let Some(host) = host_only(p) {
        return Some(Cond::IfDomain(vec![format!("*{host}")]));
    }
    if !v.at_least(15, 0) {
        return None;
    }
    Some(Cond::IfTopUrl(url_filter(p)?))
}

/// The lowercase hostname of a `||host^` pattern with nothing after the host.
fn host_only(p: &Pattern) -> Option<String> {
    split_host(p)
        .filter(|(_, rest)| !p.right_anchored && (rest.is_empty() || *rest == "^"))
        .map(|(host, _)| host)
}

/// The lowercase hostname a `||host...` pattern starts with, and the rest of
/// its body.
pub(crate) fn split_host(p: &Pattern) -> Option<(String, &str)> {
    if p.kind != PatternKind::Hostname {
        return None;
    }
    let end = p
        .body
        .find(|c: char| !(c.is_ascii_alphanumeric() || c == '-' || c == '.'))
        .unwrap_or(p.body.len());
    let (host, rest) = p.body.split_at(end);
    // A body cut at `*` (`||google.*^`) leaves a trailing dot: not a host.
    (!host.is_empty() && !host.ends_with('.')).then(|| (host.to_ascii_lowercase(), rest))
}

/// A block whose pattern starts at `host`, then a separator.
#[derive(Debug)]
pub(super) struct Anchored {
    pub(super) entry: usize,
    host: Box<str>,
    /// Unconstrained `||host^$all` (or Phase 3 `$document`) block.
    bare_all: bool,
    /// Unconstrained untyped `||host^` block covering default non-top-document types.
    bare_default: bool,
    /// Unconstrained `||host^$3p` block covering third-party default types.
    bare_third_party: bool,
    /// True when this rule itself is `$3p` (eligible to be subsumed by `bare_third_party`).
    is_third_party: bool,
    /// True for Phase 3 (`TopDoc*`) entries; kept disjoint from Phase 1 subsumption.
    top_doc_phase: bool,
    /// Requires `bare_all` (not just `bare_default`) to be safely subsumed.
    needs_all_to_subsume: bool,
}

/// Drops the blocks a bare block of the same host or a parent covers. That
/// block matches every request they match, and it sits in the same tier or a
/// later one, so every exception that cancels it cancels them too. Blocks of
/// one tier are interchangeable: no exception sits between them.
fn drop_subsumed(entries: &[Entry], anchored: &[Anchored], keep: &mut [bool]) {
    let mut bare_all: FxHashMap<&str, Tier> = FxHashMap::default();
    let mut bare_default: FxHashMap<&str, Tier> = FxHashMap::default();
    let mut bare_3p: FxHashMap<&str, Tier> = FxHashMap::default();
    let mut bare_top_doc: FxHashMap<&str, Tier> = FxHashMap::default();
    let mut bare_top_doc_3p: FxHashMap<&str, Tier> = FxHashMap::default();
    for a in anchored {
        let tier = entries[a.entry].tier;
        if a.top_doc_phase {
            if a.bare_all {
                bare_top_doc.entry(&a.host).and_modify(|t| *t = (*t).max(tier)).or_insert(tier);
            } else if a.bare_third_party {
                bare_top_doc_3p.entry(&a.host).and_modify(|t| *t = (*t).max(tier)).or_insert(tier);
            }
        } else if a.bare_all {
            bare_all.entry(&a.host).and_modify(|t| *t = (*t).max(tier)).or_insert(tier);
            bare_default.entry(&a.host).and_modify(|t| *t = (*t).max(tier)).or_insert(tier);
        } else if a.bare_default {
            bare_default.entry(&a.host).and_modify(|t| *t = (*t).max(tier)).or_insert(tier);
        } else if a.bare_third_party {
            bare_3p.entry(&a.host).and_modify(|t| *t = (*t).max(tier)).or_insert(tier);
        }
    }
    for a in anchored {
        let tier = entries[a.entry].tier;
        let covered = crate::host_labels(&a.host).any(|h| {
            if a.top_doc_phase {
                let by_all = {
                    let self_same = h == &*a.host && a.bare_all;
                    bare_top_doc.get(h).is_some_and(|&t| t > tier || (t == tier && !self_same))
                };
                if by_all {
                    return true;
                }
                if a.is_third_party {
                    let self_same = h == &*a.host && a.bare_third_party;
                    return bare_top_doc_3p.get(h).is_some_and(|&t| t > tier || (t == tier && !self_same));
                }
                return false;
            }
            let map = if a.needs_all_to_subsume { &bare_all } else { &bare_default };
            let self_same = h == &*a.host && (a.bare_all || (!a.needs_all_to_subsume && a.bare_default && !bare_all.get(h).is_some_and(|&t| t >= tier)));
            if map.get(h).is_some_and(|&t| t > tier || (t == tier && !self_same)) {
                return true;
            }
            if a.is_third_party && !a.needs_all_to_subsume {
                let self_same_3p = h == &*a.host && a.bare_third_party;
                return bare_3p.get(h).is_some_and(|&t| t > tier || (t == tier && !self_same_3p));
            }
            false
        });
        if covered {
            keep[a.entry] = false;
        }
    }
}

fn party(p: Party, exception: bool) -> Result<Option<WkLoadType>, String> {
    Ok(match p {
        Party::Any => None,
        Party::First => Some(WkLoadType::FirstParty),
        Party::Third => Some(WkLoadType::ThirdParty),
        // An exception may take a wider party, a block cannot. Same hostname
        // is within first-party; a different hostname can be first- or
        // third-party, so `$strict3p` takes no load-type.
        Party::StrictFirst if exception => Some(WkLoadType::FirstParty),
        Party::StrictThird if exception => None,
        Party::StrictFirst | Party::StrictThird => return Err("dnr:strict-party".into()),
    })
}

/// The url-filters for a rule. `$to=` with a match-all pattern becomes one
/// filter per target hostname. Other `$to=` uses are dropped for blocks and
/// ignored for exceptions.
fn urls(r: &NetworkRule, exception: bool) -> Result<Vec<String>, String> {
    Ok(filters(r, exception)?.into_iter().map(apart).collect())
}

fn filters(r: &NetworkRule, exception: bool) -> Result<Vec<String>, String> {
    let pattern = match url_filter(&r.pattern) {
        Some(u) => u,
        None if exception => vec![".*".into()],
        None => return Err("dnr:url-filter".into()),
    };
    if r.to.is_empty() {
        return Ok(pattern);
    }
    let folded = (r.to.exclude.is_empty() && r.pattern.is_match_all())
        .then(|| {
            r.to.include
                .iter()
                .map(|m| match m {
                    DomainMatcher::Hostname(h) => url_filter(&Pattern {
                        kind: PatternKind::Hostname,
                        body: format!("{h}^"),
                        ..Default::default()
                    }),
                    _ => None,
                })
                .collect::<Option<Vec<_>>>()
        })
        .flatten();
    match folded {
        Some(urls) => Ok(urls.concat()),
        None if exception => Ok(pattern),
        None => Err("dnr:to".into()),
    }
}

/// One condition per trigger. Each alternative is a separate trigger, which
/// makes a mixed include list (hostnames and entities) a union. `None` means
/// no condition. For an exception, anything inexpressible is removed.
fn domain_conds(
    list: &DomainList,
    v: SafariVersion,
    exception: bool,
) -> Result<Vec<Option<Cond>>, String> {
    let top = v.at_least(15, 0);
    let split = |items: &[DomainMatcher]| {
        let (mut hosts, mut tops, mut all) = (Vec::new(), Vec::new(), true);
        for m in items {
            match m {
                DomainMatcher::Hostname(h) => hosts.push(format!("*{h}")),
                _ => match domain_top_url(m) {
                    Some(u) if top => tops.extend(u),
                    _ => all = false,
                },
            }
        }
        (hosts, tops, all)
    };
    let (mut inc_hosts, mut inc_tops, inc_ok) = split(&list.include);
    if !inc_ok {
        // Dropping an include item would narrow the exception, so the
        // exception takes no domain condition at all.
        return if exception {
            Ok(vec![None])
        } else {
            Err("dnr:domain".into())
        };
    }
    if !inc_hosts.is_empty() || !inc_tops.is_empty() {
        if !list.exclude.is_empty() && !exception {
            return Err("dnr:domain".into());
        }
        super::cosmetic::dedup_star_domains(&mut inc_hosts);
        if !inc_tops.is_empty() {
            inc_tops.sort_unstable();
            inc_tops.dedup();
        }
        // On Safari 15+, ASCII hostnames and entities both compile to `if-top-url`,
        // so mixed include lists fold into one single trigger.
        if !inc_hosts.is_empty() && !inc_tops.is_empty() && top {
            if let Some(mut urls) = inc_hosts.iter().map(|d| host_top_url(d)).collect::<Option<Vec<String>>>() {
                urls.extend(inc_tops);
                return Ok(vec![Some(Cond::IfTopUrl(urls))]);
            }
        }
        let mut alts = Vec::new();
        if !inc_hosts.is_empty() {
            alts.push(Some(Cond::IfDomain(inc_hosts)));
        }
        if !inc_tops.is_empty() {
            alts.push(Some(Cond::IfTopUrl(inc_tops)));
        }
        return Ok(alts);
    }
    let (mut exc_hosts, mut exc_tops, exc_ok) = split(&list.exclude);
    if !exc_ok && !exception {
        return Err("dnr:domain".into());
    }
    super::cosmetic::dedup_star_domains(&mut exc_hosts);
    if !exc_tops.is_empty() {
        exc_tops.sort_unstable();
        exc_tops.dedup();
    }
    Ok(match (exc_hosts.is_empty(), exc_tops.is_empty()) {
        (true, true) => vec![None],
        (false, true) => vec![Some(Cond::UnlessDomain(exc_hosts))],
        (true, false) => vec![Some(Cond::UnlessTopUrl(exc_tops))],
        // From Safari 15 hostnames and entities are both top-URL regexes, one
        // condition. Only mixed excludes build the host regexes.
        (false, false) => match exc_hosts.iter().map(|d| host_top_url(d)).collect::<Option<Vec<String>>>() {
            Some(mut urls) if top => {
                urls.extend(exc_tops);
                vec![Some(Cond::UnlessTopUrl(urls))]
            }
            // WebKit allows one domain condition per trigger.
            _ if exception => vec![Some(Cond::UnlessDomain(exc_hosts))],
            _ => return Err("dnr:domain".into()),
        },
    })
}

/// A domain condition for one WebKit trigger. Only one is allowed per trigger.
#[derive(Debug, Clone)]
enum Cond {
    IfDomain(Vec<String>),
    UnlessDomain(Vec<String>),
    IfTopUrl(Vec<String>),
    UnlessTopUrl(Vec<String>),
}

/// One WebKit trigger, borrowed from the rule it came from.
struct Trigger<'a> {
    url: &'a str,
    case_sensitive: bool,
    types: Option<&'a [WkResourceType]>,
    load_type: Option<WkLoadType>,
    load_context: Option<WkLoadContext>,
    cond: Option<&'a Cond>,
}

/// Writes `{"trigger":{...},"action":{...}}` for `t`, with the keys in the
/// field order `WkTrigger` serializes, so the output matches `WkRule`'s.
/// `ignore` picks `ignore-previous-rules` over `block`.
fn emit(out: &mut Emitted, tier: Tier, t: &Trigger, ignore: bool, v: SafariVersion) {
    let arena = out.arena();
    let bytes = &mut out.arenas[arena];
    let start = bytes.len();
    bytes.extend_from_slice(b"{\"trigger\":{\"url-filter\":");
    crate::webkit::write_json_str(bytes, t.url);
    if t.case_sensitive {
        bytes.extend_from_slice(b",\"url-filter-is-case-sensitive\":true");
    }
    if let Some(types) = t.types {
        bytes.extend_from_slice(b",\"resource-type\":[");
        for (i, ty) in types.iter().enumerate() {
            if i > 0 {
                bytes.push(b',');
            }
            bytes.extend_from_slice(ty.json_bytes());
        }
        bytes.push(b']');
    }
    if let Some(party) = t.load_type {
        bytes.extend_from_slice(b",\"load-type\":[");
        bytes.extend_from_slice(party.json_bytes());
        bytes.push(b']');
    }
    if let Some(context) = t.load_context {
        bytes.extend_from_slice(b",\"load-context\":[");
        bytes.extend_from_slice(context.json_bytes());
        bytes.push(b']');
    }
    let head = bytes.len();
    let mut domain = None;
    if let Some(cond) = t.cond {
        // From Safari 15 a domain list is written as anchored if-top-url
        // regexes (`regex::host_top_url`), which compile faster.
        let top = |list: &[String]| v.at_least(15, 0) && list.iter().all(|d| d.is_ascii());
        match cond {
            Cond::IfDomain(list) => {
                let is_top = top(list);
                DomainSpan::write_json_parts(is_top, list, bytes);
                domain = Some(Box::new(DomainSpan {
                    head,
                    tail: bytes.len(),
                    domains: list.clone(),
                    top: is_top,
                    dirty: false,
                    cached_json: Vec::new(),
                }));
            }
            Cond::UnlessDomain(list) if top(list) => {
                bytes.extend_from_slice(b",\"unless-top-url\":");
                super::write_top_url_array(list, bytes);
            }
            Cond::UnlessDomain(list) => {
                bytes.extend_from_slice(b",\"unless-domain\":");
                super::write_json_str_array(list, bytes);
            }
            Cond::IfTopUrl(list) => {
                bytes.extend_from_slice(b",\"if-top-url\":");
                super::write_json_str_array(list, bytes);
            }
            Cond::UnlessTopUrl(list) => {
                bytes.extend_from_slice(b",\"unless-top-url\":");
                super::write_json_str_array(list, bytes);
            }
        }
    }
    bytes.extend_from_slice(b"},\"action\":");
    bytes.extend_from_slice(if ignore {
        b"{\"type\":\"ignore-previous-rules\"}"
    } else {
        b"{\"type\":\"block\"}"
    });
    bytes.push(b'}');
    let end = bytes.len();
    let page = match t.cond {
        // `into_webkit` reads the domains of `domain`, which merges can grow.
        None | Some(Cond::IfDomain(_)) => Page::Any,
        Some(Cond::UnlessDomain(list)) => Page::Unless(list.iter().map(|d| domain_host(d)).collect()),
        Some(Cond::IfTopUrl(list)) => if_page(list.iter().map(String::as_str)),
        Some(Cond::UnlessTopUrl(list)) => unless_page(list.iter().map(String::as_str)),
    };
    let context = t.load_context.as_ref().map(std::slice::from_ref);
    let load = t.load_type.as_ref().map(std::slice::from_ref);
    out.entries.push(Entry {
        tier,
        arena: arena as u32,
        start,
        end,
        domain,
        shape: Shape::new(ignore, t.url, t.types, load, context, page),
    });
}

/// uBO's types for a rule. Negated types are removed from the positive set,
/// or from the default set if none is given.
fn effective_types(r: &NetworkRule) -> ResourceTypes {
    let base = if r.types.is_empty() {
        DEFAULT_TYPES
    } else {
        r.types
    };
    base.difference(r.negated_types)
}

/// Stack-allocated trigger list (at most 2 entries: plain types + optional context trigger).
struct TypeTriggers {
    items: [([WkResourceType; 13], u8, Option<WkLoadContext>); 2],
    len: u8,
}

impl TypeTriggers {
    fn is_empty(&self) -> bool {
        self.len == 0
    }

    fn iter(&self) -> impl Iterator<Item = (&[WkResourceType], Option<WkLoadContext>)> {
        (0..self.len as usize).map(|i| {
            let (ref buf, count, ctx) = self.items[i];
            (&buf[..count as usize], ctx)
        })
    }
}

/// A WebKit resource-type list and the load-context it needs. A trigger with
/// a context cannot share resource types with one without: `load-context`
/// applies to the whole trigger, and `child-frame` also matches subresources
/// inside child frames.
fn type_triggers(types: ResourceTypes, v: SafariVersion) -> TypeTriggers {
    let modern = v.at_least(15, 0);
    let safari26 = v.at_least(26, 0);
    let mut plain = [WkResourceType::Document; 13];
    let mut plen = 0u8;
    let mut push = |t: WkResourceType| {
        if !plain[..plen as usize].contains(&t) {
            plain[plen as usize] = t;
            plen += 1;
        }
    };
    let (doc, frame) = (
        types.contains(ResourceTypes::DOC),
        types.contains(ResourceTypes::FRAME),
    );
    let mut extra: Option<(WkResourceType, WkLoadContext)> = None;
    if modern {
        if doc && frame {
            push(WkResourceType::Document);
        } else if doc {
            if safari26 {
                push(WkResourceType::TopDocument);
            } else {
                extra = Some((WkResourceType::Document, WkLoadContext::TopFrame));
            }
        } else if frame {
            if safari26 {
                push(WkResourceType::ChildDocument);
            } else {
                extra = Some((WkResourceType::Document, WkLoadContext::ChildFrame));
            }
        }
    }
    if types.contains(ResourceTypes::IMAGE) {
        push(WkResourceType::Image);
    }
    if types.contains(ResourceTypes::CSS) {
        push(WkResourceType::StyleSheet);
    }
    if types.contains(ResourceTypes::SCRIPT) {
        push(WkResourceType::Script);
    }
    if types.contains(ResourceTypes::FONT) {
        push(WkResourceType::Font);
    }
    // WebKit's `raw` expands to {fetch, websocket, other, ping} (ResourceLoadInfo.cpp),
    // saving 29 bytes per trigger whenever all four are present.
    let all_raw = v.at_least(14, 0)
        && types.contains(ResourceTypes::PING | ResourceTypes::XHR | ResourceTypes::WEBSOCKET)
        && types.intersects(ResourceTypes::OTHER | ResourceTypes::OBJECT);
    if all_raw {
        push(WkResourceType::Raw);
    }
    if types.contains(ResourceTypes::MEDIA) {
        push(WkResourceType::Media);
    }
    if !all_raw {
        if types.contains(ResourceTypes::PING) && v.at_least(14, 0) {
            push(WkResourceType::Ping);
        }
        if types.contains(ResourceTypes::XHR) {
            push(if modern { WkResourceType::Fetch } else { WkResourceType::Raw });
        }
        if types.contains(ResourceTypes::WEBSOCKET) {
            push(if modern { WkResourceType::Websocket } else { WkResourceType::Raw });
        }
        if types.intersects(ResourceTypes::OTHER | ResourceTypes::OBJECT) {
            push(if modern { WkResourceType::Other } else { WkResourceType::Raw });
        }
    }
    if !modern {
        // Preserve enum order when legacy Safari collapses XHR/Other/Websocket to Raw.
        plain[..plen as usize].sort_unstable();
    }
    let mut items = [([WkResourceType::Document; 13], 0u8, None); 2];
    let mut len = 0u8;
    if plen > 0 {
        items[len as usize] = (plain, plen, None);
        len += 1;
    }
    if let Some((t, ctx)) = extra {
        let mut buf = [WkResourceType::Document; 13];
        buf[0] = t;
        items[len as usize] = (buf, 1, Some(ctx));
        len += 1;
    }
    TypeTriggers { items, len }
}

fn type_drop_reason(types: ResourceTypes, v: SafariVersion) -> String {
    if types.contains(ResourceTypes::POPUNDER) {
        "popup: popunder-only enforcement is not implemented".into()
    } else if types.contains(ResourceTypes::POPUP) {
        "dnr:popup".into()
    } else if types.intersects(ResourceTypes::DOC | ResourceTypes::FRAME) && !v.at_least(15, 0) {
        "dnr:document-needs-safari-15".into()
    } else {
        "dnr:type".into()
    }
}

/// Compiles the network rules of `units` groups (see `compile_blocker`) in
/// parallel. Returns them in order, with their stats and the raw text of the
/// page exceptions among them.
pub(crate) fn compile_units<U>(
    ctx: &Context,
    units: usize,
    unit: U,
    safari: SafariVersion,
    use_barrier: bool,
) -> (Emitted, Stats, Vec<String>)
where
    U: Fn(usize) -> Vec<NetworkRule> + Sync,
{
    let parts = super::parallel_indices(units, |i| {
        let rules = unit(i);
        // Arenas are reserved, not grown: growing leaves the old buffers behind.
        let mut out = Emitted::with_capacity(rules.len());
        let mut stats = Stats::default();
        let mut page = Vec::new();
        for rule in rules {
            let page_exception = (rule.exception && !rule.scope.is_empty()).then(|| rule.raw.clone());
            let survivors = surviving(ctx, rule);
            let popup = |r: &NetworkRule| r.types.contains(ResourceTypes::POPUP) && !r.negated_types.contains(ResourceTypes::POPUP);
            // `@@...$doc,popup` is both a page exception and a popup allow.
            let popup_ok = survivors.iter().find(|r| popup(r))
                .filter(|r| crate::runtime::popup_rule(r).map_err(|reason| stats.drop(&reason)).is_ok());
            page.extend(page_exception.or_else(|| popup_ok.map(|r| r.raw.clone())));
            for mut r in survivors {
                if popup(&r) {
                    r.types.remove(ResourceTypes::POPUP);
                    if r.types.is_empty() { continue; }
                }
                if let Err(reason) = compile_rule(&r, safari, ctx, &mut out, None, use_barrier) {
                    stats.drop(&reason);
                }
            }
        }
        (out, stats, page)
    });
    let mut stats = Stats::default();
    let mut page = Vec::new();
    let mut arenas = Vec::with_capacity(parts.len());
    for (out, part_stats, part_page) in parts {
        stats.merge(&part_stats);
        page.extend(part_page);
        arenas.push(out);
    }
    let mut emitted = Emitted::absorb(arenas);
    dedupe_and_merge(&mut emitted);
    (emitted, stats, page)
}

/// Drops the blocks `drop_subsumed` finds covered and exact duplicates (the
/// first of each tier and rule wins), then merges
/// `if-domain` rules that differ only in their domains into the first of them.
/// Rules are compared in emission order, and the arenas are compacted once
/// the dropped ones are gone.
fn dedupe_and_merge(out: &mut Emitted) {
    let Emitted { arenas, entries, anchored, .. } = out;
    let count = entries.len();
    let mut keep = vec![true; count];
    drop_subsumed(entries, &std::mem::take(anchored), &mut keep);
    let hashes = {
        let (arenas, entries, keep): (&[Vec<u8>], &[Entry], &[bool]) = (arenas, entries, &keep);
        super::parallel_indices(count, |j| {
            if !keep[j] {
                return 0;
            }
            let e = &entries[j];
            let mut hasher = FxHasher::default();
            hasher.write(&arenas[e.arena as usize][e.start..e.end]);
            hasher.finish()
        })
    };
    // Per (tier, hash of the rule's bytes), the newest entry; `older` chains
    // the entries with the same key, and bytes decide each match exactly.
    let mut newest: FxHashMap<(Tier, u64), usize> = FxHashMap::default();
    let mut older = vec![usize::MAX; count];
    for j in 0..count {
        if !keep[j] {
            continue;
        }
        let text = &arenas[entries[j].arena as usize][entries[j].start..entries[j].end];
        let key = (entries[j].tier, hashes[j]);
        let mut duplicate = false;
        let mut candidate = newest.get(&key).copied();
        while let Some(i) = candidate {
            let other = &entries[i];
            if arenas[other.arena as usize][other.start..other.end] == *text {
                duplicate = true;
                break;
            }
            candidate = Some(older[i]).filter(|&o| o != usize::MAX);
        }
        if duplicate {
            keep[j] = false;
        } else {
            older[j] = newest.insert(key, j).unwrap_or(usize::MAX);
        }
    }
    // An `if-domain` rule whose base (the rule without that key) matches an
    // earlier kept rule's adds its domains to that rule and is dropped.
    let mut merged: FxHashMap<(Tier, bool, Vec<u8>), usize> = FxHashMap::default();
    let mut dirty_targets: Vec<usize> = Vec::new();
    for j in 0..count {
        if !keep[j] {
            continue;
        }
        let entry = &entries[j];
        let Some(span) = &entry.domain else { continue };
        let arena = &arenas[entry.arena as usize];
        let mut base = Vec::with_capacity((span.head - entry.start) + (entry.end - span.tail));
        base.extend_from_slice(&arena[entry.start..span.head]);
        base.extend_from_slice(&arena[span.tail..entry.end]);
        match merged.entry((entry.tier, span.top, base)) {
            MapEntry::Occupied(kept) => {
                let target_idx = *kept.get();
                let incoming = std::mem::take(
                    &mut entries[j].domain.as_mut().expect("if-domain rule").domains,
                );
                let target = entries[target_idx]
                    .domain
                    .as_mut()
                    .expect("merge target is an if-domain rule");
                if !target.dirty {
                    target.dirty = true;
                    dirty_targets.push(target_idx);
                }
                target.domains.extend(incoming);
                keep[j] = false;
            }
            MapEntry::Vacant(slot) => {
                slot.insert(j);
            }
        }
    }
    for idx in dirty_targets {
        if let Some(span) = entries[idx].domain.as_deref_mut() {
            super::cosmetic::dedup_star_domains(&mut span.domains);
        }
    }
    let mut index = 0;
    entries.retain(|_| {
        index += 1;
        keep[index - 1]
    });
    // Dropped rules leave gaps in their arena: slide the kept ones down, and
    // empty the arenas none of the kept rules is in.
    let mut used = vec![false; arenas.len()];
    for entry in entries.iter() {
        used[entry.arena as usize] = true;
    }
    for (arena, _) in arenas.iter_mut().zip(&used).filter(|(_, used)| !**used) {
        arena.clear();
    }
    let mut write = 0;
    let mut current = usize::MAX;
    for entry in entries.iter_mut() {
        let arena_index = entry.arena as usize;
        if arena_index != current {
            if current != usize::MAX {
                arenas[current].truncate(write);
            }
            current = arena_index;
            write = 0;
        }
        let bytes = &mut arenas[arena_index];
        let shift = entry.start - write;
        let len = entry.end - entry.start;
        bytes.copy_within(entry.start..entry.end, write);
        if let Some(span) = entry.domain.as_mut() {
            span.head -= shift;
            span.tail -= shift;
        }
        entry.start = write;
        entry.end = write + len;
        write += len;
    }
    if current != usize::MAX {
        arenas[current].truncate(write);
    }
}

#[cfg(test)]
mod tests;
