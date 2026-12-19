use super::*;

fn lines(text: &str) -> Vec<String> {
    text.lines().map(str::to_owned).collect()
}

#[test]
fn frame_regexes_avoid_hybrid_search_on_intel_macs() {
    let engine = Engine::deserialize(&Engine::build(&lines(
        r"/^news[0-9]+\.example\.com$/##+js(set, a, 1)
@@/article_[0-9]+/$generichide
",
    )).serialize()).unwrap();
    for _ in 0..2 {
        let hit = engine.lookup_frame("https://news2.example.com/article_12", None);
        assert!(hit.generichide);
        assert_eq!(hit.scriptlets.len(), 1);
        let miss = engine.lookup_frame("https://news.example.com/article_x", None);
        assert!(!miss.generichide && miss.scriptlets.is_empty());
    }
    if cfg!(all(target_os = "macos", target_arch = "x86_64")) {
        assert!(!engine.scriptlets.regexes().unwrap().get_config().get_hybrid());
        let pages = engine.page_regexes.borrow();
        assert!(!pages.values().next().unwrap().as_ref().unwrap().regex.get_config().get_hybrid());
    }
}

const RULES: &str = "\
example.com##.ad
example.com##.promo:has-text(Sponsored)
example.com##.card:style(opacity: 0.1)
example.com##+js(set-constant, adsEnabled, false)
";

fn calls(rules: &[&str], url: &str) -> Vec<Vec<String>> {
    let rules: Vec<String> = rules.iter().map(|r| r.to_string()).collect();
    Engine::build(&rules).lookup(url).scriptlets
}

fn call(parts: &[&str]) -> Vec<String> {
    parts.iter().map(|p| p.to_string()).collect()
}

fn popup_blocked(rules: &str, opener: &str, target: &str) -> bool {
    Engine::build(&lines(rules)).lookup(&format!("wbe-popup-{opener}#{target}")).popup_blocked == Some(true)
}

#[test]
fn scoped_popup_exceptions_stay_on_their_openers() {
    // uBO's lists ship `@@$popup,domain=datanodes.to,3p`. Indexed for every
    // opener, that catch-all allow switched popup blocking off everywhere.
    let rules = "||ads.example^$popup\n@@$popup,domain=datanodes.to,3p\n@@||ads.example/ok^$popup,domain=partner.example\n";
    assert!(popup_blocked(rules, "https://movies.example/watch", "https://ads.example/x"));
    assert!(!popup_blocked(rules, "https://datanodes.to/file", "https://ads.example/x"));
    assert!(!popup_blocked(rules, "https://partner.example/", "https://ads.example/ok"));
    assert!(popup_blocked(rules, "https://movies.example/", "https://ads.example/ok"));
    // An unscoped allow still applies to every opener.
    assert!(!popup_blocked("||ads.example^$popup\n@@||ads.example/ok^$popup\n", "https://movies.example/", "https://ads.example/ok"));
}

#[test]
fn popup_prefilter_literal_is_required_by_every_match() {
    for (pattern, literal) in [
        (r"^[a-z]+://([a-z0-9._-]+\.)?ads\.example[/:?#]", "ads.example"),
        (r"/pop\.php\?id=[0-9]+", "/pop.php?id="),
        (r"adsx?y{0,3}zzzz", "zzzz"),
        (r"(foo)?barbaz", "barbaz"),
        (r"a|bcdef", ""),
        (r"\x41bc", ""),
    ] {
        assert_eq!(required_literal(pattern), literal, "{pattern}");
    }
}

#[test]
fn runtime_hides_keep_class_id_generics_and_regex_domains() {
    // adblock-rust files `##.adbox` under its class/id index, which a page
    // URL alone never reads, and drops regex domains.
    let text = "##.adbox\nexample.*#@#.adbox\n~example.*###top > .a\n/exampl[e]\\.com/##.adq\n[$domain=/^www\\.rx\\.(com|net)$/]##.x\n##.g\n/exampl[e]\\.com/#@#.g\n";
    let out = crate::compile(&[crate::ListInput { text, trusted: false }], &crate::CompileOptions { safari: crate::webkit::SafariVersion::new(18, 0) });
    assert!(out.stats.dropped.is_empty(), "{:?}", out.stats.dropped);
    let engine = Engine::deserialize(&Engine::build(&out.runtime).serialize()).unwrap();
    let hide = |url: &str| engine.lookup(url).hide;
    assert_eq!(hide("https://other.com/"), ["#top > .a", ".adbox", ".g"]);
    assert_eq!(hide("https://www.example.com/"), [".adq"]);
    assert_eq!(hide("https://www.rx.net/"), ["#top > .a", ".adbox", ".g", ".x"]);
}

#[test]
fn blob_and_data_popups_are_checked() {
    // uBO's `|blob:$popup,domain=hqq.tv|waaw.to` and `|data:text$popup,domain=~clker.com`.
    let rules = "|blob:$popup,domain=hqq.tv|waaw.to\n|data:text$popup,domain=~clker.com\n$popup,domain=any.example\n";
    assert!(popup_blocked(rules, "https://hqq.tv/e/1", "blob:https://hqq.tv/abc"));
    assert!(!popup_blocked(rules, "https://other.example/", "blob:https://hqq.tv/abc"));
    assert!(popup_blocked(rules, "https://news.example/", "data:text/html,<p>a#b"));
    assert!(!popup_blocked(rules, "https://clker.com/", "data:text/html,x"));
    assert!(!popup_blocked(rules, "https://any.example/", "about:blank"));
}

#[test]
fn popup_blocks_keep_opener_domains_and_party() {
    // uBO's catch-all for streaming hosts and EasyList's `://ads.` rule,
    // both scoped by the opener tab.
    let text = "$popup,third-party,domain=streamtape.com\n://ads.$popup,domain=~ad.olx.pl\n@@||site.example/ok$popup,1p\n||site.example^$popup\n||gen.example^$popup\n||spec.example^$popup,domain=keep.example\n@@||keep.example^$genericblock\n";
    let out = crate::compile(&[crate::ListInput { text, trusted: false }], &crate::CompileOptions { safari: crate::webkit::SafariVersion::new(18, 0) });
    assert!(out.stats.dropped.is_empty(), "{:?}", out.stats.dropped);
    let engine = Engine::deserialize(&Engine::build(&out.runtime).serialize()).unwrap();
    let blocked = |opener: &str, target: &str| engine.lookup(&format!("wbe-popup-{opener}#{target}")).popup_blocked == Some(true);
    assert!(blocked("https://www.streamtape.com/e/1", "https://pop.example/"));
    assert!(!blocked("https://www.streamtape.com/e/1", "https://cdn.streamtape.com/v"));
    assert!(!blocked("https://other.example/", "https://pop.example/"));
    assert!(blocked("https://news.example/", "https://ads.foo.example/"));
    assert!(!blocked("https://ad.olx.pl/", "https://ads.foo.example/"));
    assert!(!blocked("https://www.site.example/", "https://site.example/ok"));
    assert!(blocked("https://other.example/", "https://site.example/ok"));
    assert!(!blocked("https://keep.example/", "https://gen.example/"));
    assert!(blocked("https://keep.example/", "https://spec.example/"));
}

#[test]
fn document_popup_exception_keeps_both_halves() {
    // uBO's unbreak list ships `@@||awstrack.me/*auth.coindesk.com$doc,popup`.
    let text = "##+js(set, a, 1)\n||awstrack.me^$popup\n@@||awstrack.me/*auth.coindesk.com$doc,popup\n";
    let out = crate::compile(&[crate::ListInput { text, trusted: false }], &crate::CompileOptions { safari: crate::webkit::SafariVersion::new(18, 0) });
    assert!(out.stats.dropped.is_empty(), "{:?}", out.stats.dropped);
    let engine = Engine::deserialize(&Engine::build(&out.runtime).serialize()).unwrap();
    let url = "https://awstrack.me/x?auth.coindesk.com";
    assert!(engine.lookup(url).scriptlets.is_empty());
    assert_eq!(engine.lookup(&format!("wbe-popup-https://news.example/#{url}")).popup_blocked, Some(false));
}

#[test]
fn ancestor_scriptlets_follow_the_top_page() {
    let text = "a.com>>##+js(set, x, 1)\nb.*>>##+js(set, y, 1)\nc.a.com>>#@#+js(set, x, 1)\n";
    let out = crate::compile(&[crate::ListInput { text, trusted: false }], &crate::CompileOptions { safari: crate::webkit::SafariVersion::new(18, 0) });
    assert!(out.stats.dropped.is_empty(), "{:?}", out.stats.dropped);
    let engine = Engine::deserialize(&Engine::build(&out.runtime).serialize()).unwrap();
    let names = |url: &str, top: Option<&str>| engine.lookup_frame(url, top).scriptlets.concat();
    assert_eq!(names("https://player.test/", Some("https://www.a.com/p")), ["set-constant", "x", "1"]);
    assert_eq!(names("https://player.test/", Some("https://b.co.uk/")), ["set-constant", "y", "1"]);
    assert!(names("https://player.test/", Some("https://c.a.com/")).is_empty());
    // The page itself is no ancestor.
    assert!(names("https://www.a.com/", None).is_empty());
}

#[test]
fn unsupported_operators_and_headers_are_reported_without_output() {
    for text in ["example.com##div:has-text(Ad):unknown-op(x)", "example.com##div:shadow(.ad:unknown-op(x))",
        "||example.com^$removeheader=location", "example.com##^responseheader(location)",
        "||example.com^$responseheader=set-cookie:ad"] {
        let out = crate::compile(&[crate::ListInput { text, trusted: true }], &crate::CompileOptions { safari: crate::webkit::SafariVersion::new(18, 0) });
        assert_eq!(out.stats.dropped.values().sum::<u64>(), 1, "{text}");
        assert_eq!(out.stats.native_rules, 0, "{text}");
        assert!(out.runtime.is_empty(), "{text}");
    }
}

#[test]
fn procedural_operators_never_fall_back_to_plain_hides() {
    for selector in ["div:matches-media((min-width: 1px))", "img:matches-property(naturalWidth=300)", "div:others()", "button:watch-attr(disabled):remove-attr(disabled)", "section:has(p:has-text(Ad))", "div:shadow(.ad)"] {
        let text = format!("example.com##{selector}");
        let out = crate::compile(&[crate::ListInput { text: &text, trusted: true }], &crate::CompileOptions { safari: crate::webkit::SafariVersion::new(18, 0) });
        assert!(out.stats.dropped.is_empty(), "{selector}: {:?}", out.stats.dropped);
        let engine = Engine::deserialize(&Engine::build(&out.runtime).serialize()).unwrap();
        let page = engine.lookup("https://example.com/");
        assert!(page.hide.is_empty(), "{selector}: {:?}", page.hide);
        assert_eq!(page.procedural.len(), 1, "{selector}");
        assert!(engine.lookup("https://other.com/").procedural.is_empty());
    }
}

#[test]
fn page_exceptions_apply_after_compilation_and_round_trip() {
    let source = "##[data-ad]\nexample.com##.ad\nexample.com##.ad:has-text(Ad)\nexample.com##+js(set-constant, adsEnabled, false)\n";
    for (option, hides, procedural, scripts, generic) in [
        ("elemhide", false, false, true, true),
        ("ehide", false, false, true, true),
        ("document", false, false, false, true),
        ("generichide", true, true, true, true),
        ("ghide", true, true, true, true),
    ] {
        let text = format!("{source}@@||example.com^${option}\n");
        let output = crate::compile(
            &[crate::ListInput {
                text: &text,
                trusted: false,
            }],
            &crate::CompileOptions {
                safari: crate::webkit::SafariVersion {
                    major: 18,
                    minor: 0,
                },
            },
        );
        assert!(output
            .runtime
            .iter()
            .any(|line| line == &format!("@@||example.com^${option}")));
        let mut runtime = lines(source);
        runtime.extend(output.runtime);
        let engine = Engine::deserialize(&Engine::build(&runtime).serialize()).unwrap();
        let page = engine.lookup("https://example.com/");
        assert_eq!(page.hide.contains(&".ad".to_string()), hides, "{option}");
        assert!(!page.hide.contains(&"[data-ad]".to_string()), "{option}");
        assert_eq!(!page.procedural.is_empty(), procedural, "{option}");
        assert_eq!(!page.scriptlets.is_empty(), scripts, "{option}");
        assert_eq!(page.generichide, generic, "{option}");
        let other = engine.lookup("https://example.org/");
        assert!(!other.generichide, "{option}");
        assert!(other.hide.contains(&"[data-ad]".to_string()), "{option}");
    }
}

fn page(rules: &str, url: &str) -> PagePayload {
    Engine::deserialize(&Engine::build(&lines(rules)).serialize()).unwrap().lookup(url)
}

#[test]
fn page_exception_domains_match_like_hides() {
    // adblock-rust, which answered these before, never matched an entity
    // `domain=`; uBO's lists ship `@@*$ghide,domain=streamtape.*|...`.
    let rules = "##.gen\nexample.*,shop.com##.site\n\
        @@*$shide,domain=example.*\n@@*$ghide,domain=streamtape.*\n\
        @@*$ehide,domain=skip.*|~www.skip.*\n@@*$ghide,domain=/^rx\\.(com|net)$/\n";
    // Entity `$shide`: the site hide goes, the generic one stays.
    let p = page(rules, "https://www.example.co.uk/");
    assert_eq!((p.hide.as_slice(), p.generichide), (&[".gen".to_string()][..], false));
    assert_eq!(page(rules, "https://shop.com/").hide, [".gen", ".site"]);
    // Entity `$ghide`.
    let tape = page(rules, "https://www.streamtape.net/e/1");
    assert!(tape.hide.is_empty() && tape.generichide);
    // Negated entity.
    assert!(page(rules, "https://cdn.skip.net/").generichide);
    let skip = page(rules, "https://www.skip.net/");
    assert_eq!((skip.hide.as_slice(), skip.generichide), (&[".gen".to_string()][..], false));
    // Regex domain.
    assert!(page(rules, "https://rx.com/").generichide && !page(rules, "https://www.rx.com/").generichide);
}

#[test]
fn page_exceptions_follow_ubo_options() {
    let base = "##.gen\nsite.com##.site\nsite.com##+js(set, a, 1)\n";
    let hit = |rule: &str, url: &str| page(&format!("{base}{rule}\n"), url);
    let generic_off = |rule: &str, url: &str| hit(rule, url).generichide;
    // Request types do not narrow a page exception (uBO ORs them with the
    // page type), and the page is first-party to itself.
    assert!(generic_off("@@||site.com^$ghide,xhr", "https://site.com/"));
    assert!(hit("@@||site.com^$doc,subdocument", "https://site.com/").scriptlets.is_empty());
    assert!(generic_off("@@||site.com^$ghide,1p", "https://site.com/"));
    assert!(!generic_off("@@||site.com^$ghide,3p", "https://site.com/"));
    // `$badfilter` cancels the identical filter only.
    assert!(!generic_off("@@||site.com^$ghide\n@@||site.com^$ghide,badfilter", "https://site.com/"));
    assert!(generic_off("@@||site.com^$ghide\n@@||site.com^$ehide,badfilter", "https://site.com/"));
    // A path-scoped `$document`, a pattern with a port, `to=`.
    let doc = "@@||site.com/app/$document\n@@||site.com:8443/*/x?$document";
    assert!(hit(doc, "https://www.site.com/app/1").scriptlets.is_empty());
    assert!(!hit(doc, "https://site.com/other").scriptlets.is_empty());
    assert!(hit(doc, "https://site.com:8443/a/x?q").scriptlets.is_empty());
    assert!(generic_off("@@||asd.$ghide,to=asd.homes", "https://asd.homes/"));
    assert!(!generic_off("@@||asd.$ghide,to=asd.homes", "https://asd.ink/"));
    // `$genericblock` leaves hides alone; modifier filters never except a page.
    assert!(!generic_off("@@||site.com^$genericblock", "https://site.com/"));
    assert!(!hit("@@*$document,csp=worker-src 'none',domain=site.com", "https://site.com/").scriptlets.is_empty());
    assert!(!hit("@@||site.com^$doc,removeparam", "https://site.com/").scriptlets.is_empty());
}

#[test]
fn specifichide_exception_reaches_runtime_procedurals() {
    let base = "example.com##div:has-text(ad)\n";
    let page = |text: &str| {
        let output = crate::compile(
            &[crate::ListInput { text, trusted: false }],
            &crate::CompileOptions { safari: crate::webkit::SafariVersion::new(18, 0) },
        );
        Engine::deserialize(&Engine::build(&output.runtime).serialize()).unwrap().lookup("https://example.com/")
    };
    assert_eq!(page(base).procedural.len(), 1);
    assert!(page(&format!("{base}@@||example.com^$specifichide\n")).procedural.is_empty());
}

#[test]
fn specifichide_keeps_generic_cosmetics_and_scriptlets() {
    let rules = "##[data-generic]\n\
         example.com##[data-site]\n\
         example.com##div:has-text(site)\n\
         #$#.g { color: red }\n\
         example.com#$#.s { color: red }\n\
         example.com##+js(set-constant, a, 1)";
    let engine = |text: &str| Engine::deserialize(&Engine::build(&lines(text)).serialize()).unwrap();
    let site = engine(rules).lookup("https://example.com/");
    assert_eq!(site.hide, ["[data-generic]", "[data-site]"]);
    assert_eq!(site.styles.len(), 2);
    assert_eq!(site.procedural.len(), 1);
    let page = engine(&format!("{rules}\n@@||example.com^$specifichide")).lookup("https://example.com/");
    assert_eq!(page.hide, ["[data-generic]"]);
    assert_eq!(page.styles, [".g { color: red }"]);
    assert!(page.procedural.is_empty());
    assert_eq!(page.scriptlets, [call(&["set-constant", "a", "1"])]);
    assert!(!page.generichide);
}

/// The shipped compatibility rules, read from the Swift source they live in.
fn embedded_compatibility_rules() -> &'static str {
    let source = include_str!("../../../../../../SafeGuardCore/SafeGuardCore.swift");
    source.split("static let embeddedCompatibilityRules = \"\"\"").nth(1).unwrap().split("\"\"").next().unwrap()
}

#[test]
fn embedded_mobile_youtube_request_rule_respects_exceptions() {
    let rules = embedded_compatibility_rules();
    let wanted = call(&["trusted-youtube-player-request"]);
    let opts = crate::CompileOptions { safari: crate::webkit::SafariVersion::new(18, 0) };
    let lookup = |exception: &str, url: &str| {
        let output = crate::compile(&[
            crate::ListInput { text: rules, trusted: true },
            crate::ListInput { text: exception, trusted: false },
        ], &opts);
        Engine::deserialize(&Engine::build(&output.runtime).serialize()).unwrap().lookup(url)
    };
    let url = "https://m.youtube.com/watch?v=video";
    assert!(lookup("", url).scriptlets.contains(&wanted));
    assert!(!lookup("", "https://music.youtube.com/").scriptlets.contains(&wanted));
    let untrusted = crate::compile(&[crate::ListInput {
        text: "m.youtube.com##+js(trusted-youtube-player-request)", trusted: false,
    }], &opts);
    assert!(!Engine::build(&untrusted.runtime).lookup(url).scriptlets.contains(&wanted));
    for exception in ["m.youtube.com#@#+js()", "m.youtube.com#@#+js(trusted-youtube-player-request)", "@@||m.youtube.com^$document"] {
        assert!(!lookup(exception, url).scriptlets.contains(&wanted), "{exception}");
    }
}

#[test]
fn embedded_spotify_ad_media_rule_is_limited_to_spotify_web() {
    let wanted = call(&["trusted-spotify-ad-media"]);
    let output = crate::compile(&[crate::ListInput { text: embedded_compatibility_rules(), trusted: true }], &crate::CompileOptions {
        safari: crate::webkit::SafariVersion::new(18, 0),
    });
    let engine = Engine::deserialize(&Engine::build(&output.runtime).serialize()).unwrap();
    assert!(engine.lookup("https://open.spotify.com/").scriptlets.contains(&wanted));
    assert!(!engine.lookup("https://example.com/").scriptlets.contains(&wanted));
}

#[test]
fn youtube_request_policy_follows_matching_rules_and_exceptions() {
    let rule = r#"www.youtube.com,example.com##+js(trusted-replace-fetch-response, '"adSlots"', '"no_ads"', get_watch?)"#;
    let url = "https://www.youtube.com/watch?v=video";
    let wanted = call(&["trusted-youtube-player-request"]);
    let watch = call(&[
        "set-constant",
        "ytcfg.data_.EXPERIMENT_FLAGS.web_streaming_watch",
        "false",
    ]);
    let opts = crate::CompileOptions {
        safari: crate::webkit::SafariVersion {
            major: 18,
            minor: 0,
        },
    };
    let engine = Engine::deserialize(&Engine::build(&lines(rule)).serialize()).unwrap();
    assert!(engine.lookup(url).scriptlets.contains(&wanted));
    assert!(engine.lookup(url).scriptlets.contains(&watch));
    let flag_rule = "www.youtube.com##+js(set-constant, ytcfg.data_.EXPERIMENT_FLAGS.web_streaming_watch, false)";
    let flag_exception = flag_rule.replacen("##", "#@#", 1);
    let page = Engine::build(&lines(&format!("{rule}\n{flag_exception}"))).lookup(url);
    assert!(page.scriptlets.contains(&wanted));
    assert!(!page.scriptlets.contains(&watch));
    let page = Engine::build(&lines(&format!(
        "{rule}\n{flag_rule}\nwww.youtube.com##+js(trusted-youtube-player-request)"
    )))
    .lookup(url);
    assert_eq!(page.scriptlets.iter().filter(|c| *c == &wanted).count(), 1);
    assert_eq!(page.scriptlets.iter().filter(|c| *c == &watch).count(), 1);
    assert!(!engine
        .lookup("https://example.com/")
        .scriptlets
        .contains(&wanted));
    assert!(!engine
        .lookup("https://music.youtube.com/")
        .scriptlets
        .contains(&wanted));
    for exception in [
        "www.youtube.com#@#+js()",
        "www.youtube.com#@#+js(trusted-youtube-player-request)",
        r#"www.youtube.com#@#+js(trusted-replace-fetch-response, '"adSlots"', '"no_ads"', get_watch?)"#,
        "@@||youtube.com^$document",
    ] {
        let output = crate::compile(
            &[crate::ListInput {
                text: &format!("{rule}\n{exception}"),
                trusted: true,
            }],
            &opts,
        );
        let page = Engine::build(&output.runtime).lookup(url);
        assert!(
            !page.scriptlets.contains(&wanted) && !page.scriptlets.contains(&watch),
            "{exception}"
        );
    }
    for trusted in [false, true] {
        let output = crate::compile(
            &[crate::ListInput {
                text: rule,
                trusted,
            }],
            &opts,
        );
        let page = Engine::build(&output.runtime).lookup(url);
        assert_eq!(page.scriptlets.contains(&wanted), trusted);
        assert_eq!(page.scriptlets.contains(&watch), trusted);
    }
}

#[test]
fn embedded_youtube_nocookie_embeds_match_player_rules_and_exceptions() {
    let rules = embedded_compatibility_rules();
    let wanted = call(&["trusted-youtube-player-request"]);
    let replace_fetch = call(&[
        "trusted-replace-fetch-response",
        "\"adSlots\"",
        "\"no_ads\"",
        "player?",
    ]);
    let replace_xhr = call(&[
        "trusted-replace-xhr-response",
        "\"adPlacements\"",
        "\"no_ads\"",
        "player?",
    ]);
    let opts = crate::CompileOptions {
        safari: crate::webkit::SafariVersion::new(18, 0),
    };
    let lookup = |exception: &str, url: &str| {
        let output = crate::compile(
            &[
                crate::ListInput { text: rules, trusted: true },
                crate::ListInput { text: exception, trusted: false },
            ],
            &opts,
        );
        Engine::deserialize(&Engine::build(&output.runtime).serialize())
            .unwrap()
            .lookup_frame(url, Some("https://knowyourmeme.com/videos/441349"))
    };
    for url in [
        "https://www.youtube-nocookie.com/embed/mqR7NMVmV5A?autoplay=1",
        "https://youtube-nocookie.com/embed/mqR7NMVmV5A",
    ] {
        let page = lookup("", url);
        assert!(page.scriptlets.contains(&replace_fetch), "{url}");
        assert!(page.scriptlets.contains(&replace_xhr), "{url}");
        assert!(page.scriptlets.contains(&wanted), "{url}");
        for exception in [
            "youtube-nocookie.com#@#+js()",
            "youtube-nocookie.com#@#+js(trusted-youtube-player-request)",
            "@@||youtube-nocookie.com^$document",
        ] {
            assert!(
                !lookup(exception, url).scriptlets.contains(&wanted),
                "{url} {exception}"
            );
        }
    }
}

#[test]
fn embedded_cbs_compatibility_rules_cover_admiral_and_freewheel() {
    let output = crate::compile(
        &[crate::ListInput { text: embedded_compatibility_rules(), trusted: true }],
        &crate::CompileOptions { safari: crate::webkit::SafariVersion::new(18, 0) },
    );
    let engine = Engine::deserialize(&Engine::build(&output.runtime).serialize()).unwrap();
    let page = engine.lookup("https://www.cbs.com/shows/video/ALVE01M2GCFGB0EX39HKV1CTAK5K3Q/");
    assert!(page.scriptlets.contains(&call(&["json-prune", "freeWheelAds"])));
    let json = output.webkit.as_str();
    assert!(json.contains("clearyoureyes"));
    assert!(json.contains("cbs\\\\.com/xhr/admiral/"));
    assert!(json.contains("v\\\\.fwmrm\\\\.net/ad/"));
}

#[test]
fn adguard_scripts_round_trip_with_exceptions() {
    let rules = [
        "example.com#%#//scriptlet('prevent-canvas')",
        "example.com#%#window.x = 1;",
        "sub.example.com#@%#window.x = 1;",
    ];
    let url = "https://example.com/";
    assert_eq!(
        calls(&rules, url),
        vec![
            call(&["adg:prevent-canvas"]),
            call(&["adg:js", "window.x = 1;"])
        ]
    );
    assert_eq!(
        calls(&rules, "https://sub.example.com/"),
        vec![call(&["adg:prevent-canvas"])]
    );
    // Untrusted lists never reach the runtime with raw JavaScript.
    let mut stats = crate::compile::Stats::default();
    let parsed = crate::compile::parse_list(rules[1], 0, false, &mut stats);
    assert!(parsed.is_empty(), "{parsed:?}");
}

#[test]
fn lookup_returns_matching_actions() {
    let page = Engine::build(&lines(RULES)).lookup("https://www.example.com/watch");
    assert_eq!(page.hide, vec![".ad"]);
    assert_eq!(page.procedural.len(), 2);
    assert_eq!(
        page.scriptlets,
        vec![call(&["set-constant", "adsEnabled", "false"])]
    );
    assert!(!page.generichide);
}

#[test]
fn lookup_other_host_is_empty() {
    let page = Engine::build(&lines(RULES)).lookup("https://example.org/");
    assert!(page.hide.is_empty() && page.procedural.is_empty() && page.scriptlets.is_empty());
}

#[test]
fn round_trip_keeps_payload() {
    let engine = Engine::build(&lines(RULES));
    let reloaded = Engine::deserialize(&engine.serialize()).unwrap();
    for url in ["https://example.com/", "https://example.org/"] {
        assert_eq!(engine.lookup(url), reloaded.lookup(url));
    }
}

#[test]
fn scriptlets_follow_ubo_scoping() {
    let set = call(&["set-constant", "a", "1"]);
    // Entities, subdomains, and generic rules.
    assert_eq!(
        calls(
            &["google.*##+js(set-constant, a, 1)"],
            "https://www.google.co.uk/"
        ),
        [set.clone()]
    );
    assert_eq!(
        calls(
            &["example.com##+js(set-constant, a, 1)"],
            "https://a.b.example.com:8080/x"
        ),
        [set.clone()]
    );
    assert_eq!(
        calls(&["##+js(set-constant, a, 1)"], "https://any.test/"),
        [set.clone()]
    );
    assert!(calls(
        &["example.com##+js(set-constant, a, 1)"],
        "https://notexample.com/"
    )
    .is_empty());
    // Excluded subdomain, exact exception, and `#@#+js()`.
    let scoped = "example.com,~a.example.com##+js(set-constant, a, 1)";
    assert!(calls(&[scoped], "https://a.example.com/").is_empty());
    assert_eq!(calls(&[scoped], "https://b.example.com/"), [set.clone()]);
    let other = "example.com##+js(abort-on-property-read, b)";
    assert_eq!(
        calls(
            &[
                "example.com##+js(set-constant, a, 1)",
                other,
                "example.com#@#+js(set-constant, a, 1)"
            ],
            "https://example.com/"
        ),
        [call(&["abort-on-property-read", "b"])]
    );
    assert!(calls(
        &[other, "sub.example.com#@#+js()"],
        "https://sub.example.com/"
    )
    .is_empty());
    assert_eq!(
        calls(&[other, "sub.example.com#@#+js()"], "https://example.com/").len(),
        1
    );
}

#[test]
fn scriptlet_tables_find_each_host_and_reject_truncation() {
    let rules: Vec<String> = (0..60)
        .map(|i| format!("site{i}.example##+js(set-constant, a{i}, 1)"))
        .collect();
    let bytes = Engine::build(&rules).serialize();
    let engine = Engine::deserialize(&bytes).unwrap();
    for i in 0..60 {
        let name = format!("a{i}");
        let page = engine.lookup(&format!("https://www.site{i}.example/"));
        assert_eq!(page.scriptlets, vec![call(&["set-constant", &name, "1"])]);
    }
    assert!(engine
        .lookup("https://site60.example/")
        .scriptlets
        .is_empty());
    let empty = Engine::deserialize(&Engine::build(&[]).serialize()).unwrap();
    assert!(empty.lookup("https://site1.example/").scriptlets.is_empty());
    assert!(Engine::deserialize(&bytes[..bytes.len() - 1]).is_err());
    let mut bad = bytes.clone();
    *bad.last_mut().unwrap() = 2;
    assert!(Engine::deserialize(&bad).is_err());
    assert!(Engine::deserialize(&[bytes.as_slice(), &[0]].concat()).is_err());
}

#[test]
fn invalid_input_is_an_error() {
    assert!(Engine::deserialize(b"junk").is_err());
    assert!(Engine::deserialize(&[]).is_err());
}
#[test]
fn adguard_css_exceptions_and_media_survive_compile_and_reload() {
    let text = "example.com#@#+js()\nexample.com#$#.ad { color: red }\nexample.com#@$#.ad { color: red }\nexample.com#$#@media (max-width: 768px) { .ad { margin: 0 !important; } }";
    let output = crate::compile(&[crate::ListInput { text, trusted: true }], &crate::CompileOptions { safari: crate::webkit::SafariVersion::new(18, 0) });
    assert!(output.stats.dropped.is_empty(), "{:?}", output.stats.dropped);
    let engine = Engine::deserialize(&Engine::build(&output.runtime).serialize()).unwrap();
    let page = engine.lookup("https://example.com/");
    assert!(page.procedural.is_empty(), "CSS exception must cancel the style action");
    let payload = serde_json::to_value(page).unwrap();
    assert_eq!(payload["styles"][0], "@media (max-width: 768px) { .ad { margin: 0 !important; } }");
    assert_eq!(serde_json::to_value(engine.lookup("https://other.com/")).unwrap()["styles"], serde_json::json!([]));
}

#[test]
fn scriptlet_regex_domains_and_excluded_exception_domains() {
    let set = call(&["set-constant", "a", "1"]);
    assert_eq!(calls(&[r"/example\.com$/##+js(set, a, 1)"], "https://www.example.com/"), [set.clone()]);
    assert!(calls(&[r"/example\.com$/##+js(set, a, 1)"], "https://other.com/").is_empty());
    assert_eq!(calls(&[r"/^[^.]+\.example\..+$/##+js(set, a, 1)"], "https://sub.example.org/"), [set.clone()]);
    assert!(calls(&[r"/^[^.]+\.example\..+$/##+js(set, a, 1)"], "https://example.org/").is_empty());
    // uBO ignores the negated hostnames of an exception (uBlock#3375): it
    // covers all of example.com, and one with only negated hostnames is
    // dropped for scriptlets but global for cosmetics.
    let filters = ["example.com##+js(set, a, 1)", "example.com,~keep.example.com#@#+js(set, a, 1)"];
    assert!(calls(&filters, "https://keep.example.com/").is_empty());
    assert_eq!(calls(&["##+js(set, a, 1)", "~keep.example.com#@#+js(set, a, 1)"], "https://other.com/"), [set]);
    let hides = Engine::build(&lines("wp.pl##.x\n~www.wp.pl,wp.pl#@#.x\n##.g\n~keep.example.com#@#.g\n"));
    assert!(hides.lookup("https://www.wp.pl/").hide.is_empty());
    assert!(hides.lookup("https://keep.example.com/").hide.is_empty());
}

#[test]
fn negated_domains_of_a_filter_except_its_call_there() {
    // uBO compiles `~foo.example.com` as an exception on that host
    // (scriptlet-filtering-core.js, cosmetic-filtering.js).
    let rules = lines("~foo.example.com,example.com##+js(aopr, x)\nfoo.example.com##+js(aopr, x)\nexample.com##+js(aopr, y)\n~foo.example.com,example.com##.a\nfoo.example.com##.a\n");
    let engine = Engine::build(&rules);
    let page = engine.lookup("https://foo.example.com/");
    assert_eq!(page.scriptlets, [call(&["abort-on-property-read", "y"])]);
    assert!(page.hide.is_empty());
    assert_eq!(engine.lookup("https://example.com/").hide, [".a"]);
    assert!(engine.scriptlets.rules.rules("example.com").iter().all(|(_, ex)| ex.is_empty()));
    assert!(calls(&["~/[invalid/##+js(aopr, x)"], "https://example.com/").is_empty());
    // A network filter's negated domain only narrows it.
    let popups = "||ads.example^$popup,domain=~foo.example.com\n||ads.example^$popup,domain=foo.example.com\n";
    assert!(popup_blocked(popups, "https://foo.example.com/", "https://ads.example/"));
}

#[test]
fn generic_adguard_styles_survive_scriptlet_exceptions() {
    let text = "#$#.ad { color: red }\nexample.com#@#+js()\nskip.example.com#@$#.ad { color: red }";
    let output = crate::compile(&[crate::ListInput { text, trusted: false }], &crate::CompileOptions { safari: crate::webkit::SafariVersion::new(18, 0) });
    assert!(output.stats.dropped.is_empty());
    let engine = Engine::deserialize(&Engine::build(&output.runtime).serialize()).unwrap();
    assert!(engine.lookup("https://skip.example.com/").styles.is_empty());
    for host in ["example.com", "other.com"] {
        assert_eq!(engine.lookup(&format!("https://{host}/")).styles, [".ad { color: red }"]);
    }
}

#[test]
fn wildcard_scriptlet_scopes_survive_reload() {
    let text = r"*,example.com,~skip.example.com,~/blocked\.net$/##+js(set, a, 1)";
    let output = crate::compile(&[crate::ListInput { text, trusted: true }], &crate::CompileOptions { safari: crate::webkit::SafariVersion::new(18, 0) });
    assert!(output.stats.dropped.is_empty());
    let engine = Engine::deserialize(&Engine::build(&output.runtime).serialize()).unwrap();
    for host in ["example.com", "other.com"] {
        assert_eq!(engine.lookup(&format!("https://{host}/")).scriptlets, [call(&["set-constant", "a", "1"])]);
    }
    for host in ["skip.example.com", "blocked.net"] {
        assert!(engine.lookup(&format!("https://{host}/")).scriptlets.is_empty());
    }
}

#[test]
fn plain_important_style_actions_lower_to_user_stylesheets() {
    let text = "\
gerbeaud.com,artnet.com###newsletterModal:style(display: none !important;)
gerbeaud.com,artnet.com##.modal-backdrop:style(display: none !important;)
gerbeaud.com,artnet.com##body:style(overflow: auto !important;)
@@||artnet.com^$generichide
example.com##.keep:style(opacity: 0.1)
example.com##path:style(d: path(\"M0 0\") !important)
example.com##:matches-path(/p) .p:style(display: none !important)
example.com##div:has-text(Ad):style(display: none !important)
example.com##.cancelled:style(color: red !important)
example.com#@#.cancelled:style(color: red !important)
example.com##.cancelled-adg:style(color: blue !important)
example.com#@$#.cancelled-adg { color: blue !important }
example.com##.spaced:style(margin: 0 ! important; padding: 0 !important)
";
    let output = crate::compile(
        &[crate::ListInput { text, trusted: false }],
        &crate::CompileOptions { safari: crate::webkit::SafariVersion::new(18, 0) },
    );
    let engine = Engine::deserialize(&Engine::build(&output.runtime).serialize()).unwrap();

    let artnet = engine.lookup("https://www.artnet.com/");
    assert!(artnet.generichide);
    assert!(artnet.procedural.is_empty(), "plain !important :style() should not need procedural.js: {:?}", artnet.procedural);
    for expected in [
        "#newsletterModal { display: none !important; }",
        ".modal-backdrop { display: none !important; }",
        "body { overflow: auto !important; }",
    ] {
        assert!(artnet.styles.contains(&expected.to_string()), "missing {expected} in {:?}", artnet.styles);
    }

    let example = engine.lookup("https://example.com/p");
    assert_eq!(example.styles, [".spaced { margin: 0 ! important; padding: 0 !important }"]);
    assert_eq!(example.procedural.len(), 4, "non-!important, svg d:path, :matches-path, and procedural :style() stay in procedural: {:?}", example.procedural);
}

#[test]
fn generic_rules_with_shared_calls_keep_disjoint_exclusions() {
    let popups = "||ads.example^$popup,domain=~a.com\n||ads.example^$popup,domain=~b.com\n";
    assert!(popup_blocked(popups, "https://a.com/", "https://ads.example/"));
    assert!(popup_blocked(popups, "https://b.com/", "https://ads.example/"));
    let single_excluded = "||ads.example^$popup,domain=~a.com\n";
    assert!(!popup_blocked(single_excluded, "https://a.com/", "https://ads.example/"));
    assert!(popup_blocked(single_excluded, "https://b.com/", "https://ads.example/"));
}

#[test]
fn generic_index_respects_generichide_exclusions_and_subframe_ancestors() {
    let rules = "\
##.uncond-hide
~skip.example##.cond-hide
##+js(set, g, 1)
~skip.example##+js(set, c, 1)
top.example>>##+js(set, anc, 1)
@@||ghide.example^$generichide
";
    let engine = Engine::deserialize(&Engine::build(&lines(rules)).serialize()).unwrap();
    let plain = engine.lookup_frame("https://other.example/", Some("https://top.example/"));
    assert_eq!(plain.hide, [".cond-hide", ".uncond-hide"]);
    assert_eq!(
        plain.scriptlets,
        vec![
            call(&["set-constant", "g", "1"]),
            call(&["set-constant", "c", "1"]),
            call(&["set-constant", "anc", "1"]),
        ]
    );
    let skipped = engine.lookup("https://sub.skip.example/");
    assert_eq!(skipped.hide, [".uncond-hide"]);
    assert_eq!(skipped.scriptlets, vec![call(&["set-constant", "g", "1"])]);
    let ghide = engine.lookup("https://ghide.example/");
    assert!(ghide.hide.is_empty() && ghide.generichide);
    assert_eq!(
        ghide.scriptlets,
        vec![
            call(&["set-constant", "g", "1"]),
            call(&["set-constant", "c", "1"]),
        ]
    );
}

#[test]
fn placeholder_hides_lower_to_user_stylesheets_with_exception_support() {
    let text = "\
amazon.com##input::placeholder
amazon.com##input::-webkit-input-placeholder
amazon.com##input::placeholder, .sponsored-box
amazon.com##input[placeholder=\"::placeholder\"]
amazon.com##input:placeholder-shown
##textarea::placeholder
safe.example#@#textarea::placeholder
";
    let output = crate::compile(
        &[crate::ListInput { text, trusted: false }],
        &crate::CompileOptions { safari: crate::webkit::SafariVersion::new(18, 0) },
    );
    let engine = Engine::deserialize(&Engine::build(&output.runtime).serialize()).unwrap();

    let amazon = engine.lookup("https://www.amazon.com/");
    assert!(
        amazon.styles.contains(&"input::placeholder { opacity: 0 !important; visibility: hidden !important; color: transparent !important; }".to_string()),
        "missing ::placeholder style in {:?}", amazon.styles
    );
    assert!(
        amazon.styles.contains(&"input::-webkit-input-placeholder { opacity: 0 !important; visibility: hidden !important; color: transparent !important; }".to_string()),
        "missing ::-webkit-input-placeholder style in {:?}", amazon.styles
    );
    assert!(
        amazon.styles.contains(&".sponsored-box { display: none !important; }\ninput::placeholder { opacity: 0 !important; visibility: hidden !important; color: transparent !important; }".to_string()),
        "missing mixed selector split in {:?}", amazon.styles
    );
    assert!(
        amazon.styles.contains(&"textarea::placeholder { opacity: 0 !important; visibility: hidden !important; color: transparent !important; }".to_string()),
        "missing generic textarea::placeholder in {:?}", amazon.styles
    );
    assert!(amazon.hide.is_empty(), "placeholder rules should not emit wbe:hide: {:?}", amazon.hide);

    let safe = engine.lookup("https://safe.example/");
    assert!(
        !safe.styles.iter().any(|s| s.contains("textarea::placeholder")),
        "#@# exception should cancel textarea::placeholder on safe.example: {:?}", safe.styles
    );
}

#[test]
fn required_literal_survives_trailing_separator_alternation() {
    let trailing = r"^[a-z]+://([a-z0-9._-]+\.)?mcloud\.to/embed[^a-zA-Z0-9_.%-]|^[a-z]+://([a-z0-9._-]+\.)?mcloud\.to/embed$";
    assert_eq!(required_literal(trailing), "mcloud.to/embed");
    assert_eq!(required_literal(r"^https?://(www|m)\.example\.com/ads"), ".example.com/ads");
    assert_eq!(required_literal(r"foo\.example/a|bar\.example/b"), "");
    assert_eq!(required_literal(r"^[a-z]+://[]|a]example\.com/path$"), "example.com/path");

    let engine = Engine::deserialize(&Engine::build(&lines(
        "||mcloud.to/embed^$popup\n||other.invalid/path^$popup\n",
    )).serialize()).unwrap();
    // Unrelated popup target must not compile the trailing-separator rules.
    assert!(!engine.lookup("wbe-popup-https://opener.example/#https://unrelated.example/page").popup_blocked.unwrap());
    assert_eq!(engine.popup_regexes.borrow().len(), 0);
    // Matching target compiles only the rule whose literal matched.
    assert!(engine.lookup("wbe-popup-https://opener.example/#https://mcloud.to/embed").popup_blocked.unwrap());
    assert!(engine.lookup("wbe-popup-https://opener.example/#https://mcloud.to/embed?x=1").popup_blocked.unwrap());
    assert_eq!(engine.popup_regexes.borrow().len(), 1);

    // Mixing literal-only and hybrid-DFA regexes must work without cache-reset mismatches.
    let mixed = Engine::deserialize(&Engine::build(&lines(
        "@@/(foo1|bar1)/$generichide\n@@/complex_[a-z0-9]+_(?:a|b|c)/$generichide\n",
    )).serialize()).unwrap();
    assert!(!mixed.lookup("https://example.com/nope").generichide);
    assert!(mixed.lookup("https://example.com/complex_x9_b").generichide);
    assert!(mixed.lookup("https://example.com/bar1").generichide);
}
