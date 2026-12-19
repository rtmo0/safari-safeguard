import assert from 'node:assert/strict';
import { readFileSync, readdirSync } from 'node:fs';
import { resolve, dirname } from 'node:path';
import { fileURLToPath } from 'node:url';

const root = resolve(dirname(fileURLToPath(import.meta.url)), '..');
const read = (rel) => readFileSync(resolve(root, rel), 'utf8');

const failures = [];
function check(name, cond, detail = '') {
  if (!cond) failures.push(detail ? `${name}: ${detail}` : name);
}

// 1. Concentric corner geometry (R_outer == R_inner + inset) & continuous squircles
{
  const iconBadge = read('SafeGuard/IconBadge.swift');
  check(
    'IconBadge concentric ringCornerRadius',
    iconBadge.includes('cornerRadius + ringOutset') && !iconBadge.includes('ringSize * 0.25'),
    'IconBadge and DarkReaderSwatchBadge must compute ringCornerRadius = cornerRadius + ringOutset (not ringSize * 0.25)',
  );
  check(
    'CoreTileBadge real destinationOut cutout mask',
    iconBadge.includes('.blendMode(.destinationOut)') && !iconBadge.includes('cutoutBackground'),
    'CoreTileBadge must use a destinationOut cutout mask instead of a painted cutoutBackground disc',
  );

  const basicFilters = read('SafeGuard/BasicFiltersView.swift');
  check(
    'CoreProtectionTile concentric macOS shape and matching hit shape',
    !basicFilters.includes('RoundedRectangle(cornerRadius: 12, style: .continuous)\n                    .fill(cardBackground)')
      && !basicFilters.includes('cutoutBackground:'),
    'CoreProtectionTile macOS shape must use concentric radius matching its contentShape and drop cutoutBackground',
  );

  for (const rel of ['SafeGuard/OnboardingView.swift', 'SafeGuard/SelectionIndicator.swift', 'SafeGuard/StatCard.swift']) {
    const src = read(rel);
    const circularRect = /RoundedRectangle\(\s*cornerRadius:\s*[^,)]+\s*\)/g;
    const matches = src.match(circularRect) || [];
    check(
      `${rel} uses continuous squircles only`,
      matches.length === 0,
      `found circular RoundedRectangle(cornerRadius:) without style: .continuous: ${matches.join(', ')}`,
    );
  }
}

// 2. Unified SwiftUI motion physics & Reduce Motion discipline
{
  const designSystem = read('SafeGuard/LiquidGlassDesignSystem.swift');
  check(
    'LiquidGlassDesignSystem defines unified Motion tokens',
    designSystem.includes('enum Motion')
      && designSystem.includes('static let micro')
      && designSystem.includes('static let fade')
      && designSystem.includes('static let layout')
      && designSystem.includes('static let accent')
      && designSystem.includes('static let spin'),
    'Motion enum with micro/fade/layout/accent/spin tokens must be defined in LiquidGlassDesignSystem.swift',
  );
  check(
    'LiquidGlassDesignSystem removes macOS white-stroke halo hack',
    !designSystem.includes('.stroke(Color.white.opacity(0.12)'),
    'Remove macOS Color.white.opacity(0.12) border stroke from liquidGlassCompat',
  );

  // Key refactored UI files should use Motion tokens instead of stray raw easeInOut/spring durations.
  const swiftFiles = [
    'SafeGuard/BasicFiltersView.swift',
    'SafeGuard/BasicExtrasView.swift',
    'SafeGuard/ProtectionHero.swift',
    'SafeGuard/OnboardingView.swift',
    'SafeGuard/SettingsView.swift',
    'SafeGuard/ApplyProgressField.swift',
    'SafeGuard/SheetDesignSystem.swift',
    'SafeGuard/FilterInfoView.swift',
    'SafeGuard/ContentInfoMetadata.swift',
    'SafeGuard/LogsView.swift',
    'SafeGuard/ContentSettingsView.swift',
    'SafeGuard/SourceViewerControls.swift',
  ];
  const rawAnimPattern = /\.(?:easeInOut|easeOut|easeIn)\s*\(\s*duration:|\.spring\s*\(\s*response:|\.smooth\s*\(\s*duration:/g;
  for (const rel of swiftFiles) {
    const src = read(rel);
    const hits = src.match(rawAnimPattern) || [];
    check(
      `${rel} uses unified Motion tokens`,
      hits.length === 0,
      `found ${hits.length} raw animation curve(s): ${hits.slice(0, 4).join(', ')}`,
    );
  }
}

// 3. macOS/iOS Sheet sizing, UX state graph, and copy integrity
{
  const sheetDS = read('SafeGuard/SheetDesignSystem.swift');
  check(
    'SheetDesignSystem provides macSheetSize clamping helper',
    sheetDS.includes('func macSheetSize('),
    'Add macSheetSize(width:idealHeight:) to clamp macOS sheets to host window height',
  );

  const upgradeNotice = read('SafeGuard/UpgradeNoticeView.swift');
  check(
    'UpgradeNoticeView has no stale Show All Filter Lists footer or Settings -> Advanced copy',
    !upgradeNotice.includes('Show All Filter Lists at the bottom')
      && !upgradeNotice.includes('Settings → Advanced'),
    'UpgradeNoticeView must reference Settings -> General ("Show All Lists"), not removed UI',
  );
  check(
    'UpgradeNoticeView routes mode switch through unified notification',
    !upgradeNotice.includes('appMode = appMode == .basic')
      && upgradeNotice.includes('.safeguardSetAppModeRequest'),
    'UpgradeNoticeView must post .safeguardSetAppModeRequest instead of mutating appMode directly',
  );
  const noticeBodies = [
    'Safe Guard now opens with a simpler layout, with a few switches in place of the long list. It uses the same engine, and your enabled protection stays active. Turn on Show All Lists in Settings → General anytime, or choose Show All Lists below.',
    'Safe Guard has a new simpler layout with a few switches in place of the long list. Because you have custom lists or userscripts, Safe Guard kept showing all your lists. Try the simpler layout below or toggle Show All Lists anytime in Settings → General.',
    "This upgrade replaces the AdGuard converter with Safe Guard's own engine built for uBlock Origin rules, so more rules work in Safari. Your enabled AdGuard lists are swapped for matching uBO lists once downloaded.",
    'Your custom lists, userscripts, Element Zapper rules, and site settings stay with you, aside from a few retired lists removed for compatibility. Most AdGuard lists remain available under Show All Lists if you want them back.',
  ];
  for (const dir of readdirSync(resolve(root, 'SafeGuard')).filter((d) => d.endsWith('.lproj'))) {
    const loc = read(`SafeGuard/${dir}/Localizable.strings`);
    for (const key of noticeBodies) {
      check(
        `${dir} localizes UpgradeNoticeView copy`,
        loc.includes(`"${key}" =`),
        `Missing UpgradeNoticeView localization key in SafeGuard/${dir}/Localizable.strings`,
      );
    }
  }

  const safeguardApp = read('SafeGuard/SafeGuardApp.swift');
  check(
    'safeguardApp menu toggle routes mode switch through unified notification',
    // The app has no main window or menu-bar mode toggle anymore; only guard
    // against reintroducing a direct appMode mutation.
    !safeguardApp.includes('appMode = newMode'),
    'safeguardApp must not mutate appMode directly; post .safeguardSetAppModeRequest',
  );

  const contentView = read('SafeGuard/ContentView.swift');
  check(
    'Basic mode rule-limit presentation does not use an unclosable macOS .sheet',
    !contentView.includes('.sheet(isPresented: $showingBasicRuleLimitSheet)'),
    'Use .infoPresentation for Basic rule-limit capacity detail on macOS',
  );

  const onboarding = read('SafeGuard/OnboardingView.swift');
  check(
    'OnboardingView uses OnboardingFlowReducer',
    onboarding.includes('OnboardingFlowReducer') && !onboarding.includes('HStack(alignment: .top, spacing: 12)'),
    'OnboardingView must use OnboardingFlowReducer and .firstTextBaseline header counter alignment',
  );
}

// 4. Extension Popup CSS/HTML/JS & Element Zapper optical, concentricity, motion, and a11y invariants
{
  const popupCSS = read('SafeGuard Extension/Resources/pages/popup/popup.css');
  const popupHTML = read('SafeGuard Extension/Resources/pages/popup/popup.html');
  const popupJS = read('SafeGuard Extension/Resources/pages/popup/popup.js');

  check(
    'popup.css defines unified motion custom properties',
    popupCSS.includes('--ease:') && popupCSS.includes('--dur-fade:') && popupCSS.includes('--dur-move:'),
    'popup.css must define --ease, --dur-fade, --dur-move',
  );
  check(
    'popup.css has no Material easing or stray ease-in-out',
    !popupCSS.includes('cubic-bezier(0.4, 0, 0.2, 1)') && !popupCSS.includes('ease-in-out'),
    'Replace Material curve and ease-in-out in popup.css with var(--ease)',
  );
  check(
    'popup.css switch knob animates transform via ::after pseudo-element',
    popupCSS.includes('.slider::after')
      && popupCSS.includes('translateX(20px)')
      && !popupCSS.includes('radial-gradient(circle 13.5px'),
    'Use .slider::after with translateX(20px) so the switch knob slides smoothly instead of jumping',
  );
  check(
    'popup.css provides visible keyboard focus rings for switches and inset disclosure rings',
    popupCSS.includes('.switch input:focus-visible + .slider')
      && popupCSS.includes('.disclosure:focus-visible')
      && popupCSS.includes('outline-offset: -2px'),
    'Add focus-visible ring for switches and inset focus-visible ring for disclosures',
  );
  check(
    'popup.css supports text-box optical trim for cap-height centering',
    popupCSS.includes('text-box: trim-both cap alphabetic') || popupCSS.includes('text-box-trim: trim-both'),
    'Add progressive @supports text-box cap-height centering in popup.css',
  );
  check(
    'popup.css keeps light-mode grouped card contrast',
    popupCSS.includes('--background: #f2f2f7;'),
    'Use grouped canvas #f2f2f7 behind #ffffff cards in light mode',
  );
  check(
    'popup.html uses centered SVG chevrons and even Zapper dash pathLength',
    popupHTML.includes('pathLength="36"') && /<svg[^>]*class="chevron"/.test(popupHTML),
    'Use centered 16x16 SVG chevrons and pathLength="36" on Zapper dashed icon',
  );
  check(
    'popup.js reads disclosure transition duration from computed CSS instead of hardcoding DISCLOSURE_DURATION_MS',
    !popupJS.includes('DISCLOSURE_DURATION_MS') && popupJS.includes('transitionDuration'),
    'Drive disclosure hide timeout from getComputedStyle(panel).transitionDuration',
  );

  const zapperPickerSrc = read('extension-src/zapper-picker.js');
  const zapperPickerShipped = read('SafeGuard Extension/Resources/zapper-picker.js');
  const zapperContentShipped = read('SafeGuard Extension/Resources/zapper-content.js');
  check(
    'zapper-picker.js concentric radii (22 - 1 - 8 = 13px panel buttons; 14 - 1 - 4 = 9px overflow)',
    zapperPickerSrc.includes('border-radius: 13px;') && zapperPickerSrc.includes('.safeguard-rule-form { display: flex; flex-direction: column; gap: 6px; padding: 0; }'),
    'Panel buttons must use 13px radius and rule-form padding 0 for exact concentricity',
  );
  check(
    'zapper-picker.js unified motion tokens and reduced-motion guard',
    zapperPickerSrc.includes('--ease:')
      && zapperPickerSrc.includes('--dur-move:')
      && zapperPickerSrc.includes('prefers-reduced-motion: reduce')
      && zapperPickerSrc.includes('var(--dur-move) var(--ease)'),
    'Zapper must use shared CSS motion tokens and respect prefers-reduced-motion',
  );
  check(
    'zapper-picker.js keyboard accessibility (inert overflow menu + focus-visible ring)',
    zapperPickerSrc.includes('overflowMenu.inert') && zapperPickerSrc.includes(':focus-visible'),
    'Zapper must toggle overflowMenu.inert and restore :focus-visible outline under all: initial',
  );
  check(
    'zapper-picker.js light-mode danger contrast >= 4.5:1',
    zapperPickerSrc.includes('rgb(215,0,21)') || zapperPickerSrc.includes('rgb(215, 0, 21)'),
    'Light-mode danger color must meet WCAG AA contrast (>= 4.5:1)',
  );
  check(
    'shipped Resources/zapper-picker.js is in sync with extension-src/zapper-picker.js',
    zapperPickerShipped.includes('border-radius:13px') || zapperPickerShipped.includes('border-radius: 13px'),
    'Re-run scripts/minify-extension-js.sh after editing extension-src/zapper-picker.js',
  );
  check(
    'shipped Resources/zapper-content.js excludes picker UI overlay',
    !zapperContentShipped.includes('safeguard-zapper-root'),
    'zapper-content.js must remain lightweight without picker UI',
  );
}

// 5. CodeMirror polish
{
  const cm = read('SafeGuard/Resources/CodeMirror/codemirror.html');
  check(
    'codemirror.html uses Apple system colors and hover media guard',
    cm.includes('-apple-system-label') && cm.includes('@media (hover: hover)'),
    'Use Apple system label colors and @media (hover: hover) in codemirror.html',
  );

  const cmSource = read('scripts/codemirror-build/editor.js');
  const cmBundle = read('SafeGuard/Resources/CodeMirror/codemirror.bundle.js');
  check(
    'CodeMirror uses non-sticky gutters so transparent line numbers do not overlap scrolled text',
    cmSource.includes('gutters({ fixed: false })') && cmBundle.includes('fixed:!1'),
    'Keep gutters({ fixed: false }) in scripts/codemirror-build/editor.js and rebuild codemirror.bundle.js',
  );
}

// 6. Basic Hero clipping prevention & "Other" wording across all locales
{
  const hero = read('SafeGuard/ProtectionHero.swift');
  check(
    'ExtensionStatusRing insets perimeter strokes inside medallionSize',
    hero.includes('applyingRingLayer\n                    .padding(ringLineWidth / 2)')
      && hero.includes('.padding(ringLineWidth / 2)\n                .frame(width: medallionSize, height: medallionSize)'),
    'Inset applyingRingLayer and SegmentedExtensionRingShapeLayer by ringLineWidth / 2 so strokes never bleed outside medallionSize',
  );
  check(
    'ProtectionHero scopes TimelineView to relative-time subtitle only',
    !hero.includes('var body: some View {\n        TimelineView(')
      && hero.includes('private var subtitleView: some View'),
    'Keep TimelineView scoped to subtitleView so ProtectionHero layout updates cleanly inside iOS List cells',
  );

  const basicFilters = read('SafeGuard/BasicFiltersView.swift');
  const basicExtras = read('SafeGuard/BasicExtrasView.swift');
  check(
    'Basic Filters and Extras use "Other" instead of "Also on"',
    !basicFilters.includes('Text("Also on")')
      && !basicFilters.includes('String(localized: "Also on")')
      && !basicExtras.includes('groupSection(title: "Also on"')
      && basicFilters.includes('Text("Other")')
      && basicExtras.includes('groupSection(title: "Other"'),
    'Rename "Also on" to "Other" in BasicFiltersView and BasicExtrasView',
  );

  for (const dir of readdirSync(resolve(root, 'SafeGuard')).filter((d) => d.endsWith('.lproj'))) {
    const loc = read(`SafeGuard/${dir}/Localizable.strings`);
    check(
      `${dir} localizes "Other" and removes obsolete "Also on"`,
      loc.includes('"Other" =') && !loc.includes('"Also on" ='),
      `Ensure SafeGuard/${dir}/Localizable.strings defines "Other" and omits "Also on"`,
    );
  }
}

// 7. Filters header simplification & engine-split Applied Rules sheet
{
  const contentView = read('SafeGuard/ContentView.swift');
  const ruleCounts = read('SafeGuard/AppFilterManager+RuleCounts.swift');
  check(
    'Filters header uses single StatsCardsView row without total Filter Lists card or FiltersRuleCapacityCard',
    !contentView.includes('struct FiltersRuleCapacityCard')
      && !contentView.includes('title: "Filter Lists"')
      && contentView.includes('showOnlyEnabledLists.toggle()')
      && !contentView.includes('meter: capacityMeter'),
    'Keep Filters top header as a single two-card StatsCardsView row (Enabled + Safari Rules without bottom meter bar)',
  );
  check(
    'Safari Rules stat card displays raw converted rule count instead of percentage or Full label',
    contentView.includes('appliedSafariRulesCount.formatted()')
      && contentView.includes('"~\\(sourceRulesCount.formatted())"')
      && !contentView.includes('LocalizedFormatting.percent(appliedFraction)')
      && !contentView.includes('String(localized: "Full")'),
    'Show formatted rule counts on the Safari Rules StatCard while keeping percentage breakdown in RuleCapacityPopoverView',
  );
  check(
    'Filters capacity warning tracks overall Safari rule and iOS-only total byte capacity at >=95%',
    ruleCounts.includes('var safariByteCapacityFraction: Double')
      && ruleCounts.includes('guard sizeLimit > 0 else { return 0 }')
      && contentView.includes('max(filterManager.safariRuleCapacityFraction, filterManager.safariByteCapacityFraction)')
      && contentView.includes('capacityFraction >= 0.95')
      && contentView.includes('if !isUnapplied && sizeLimit > 0 && sizeFraction >= 0.85')
      && !contentView.includes('exclamationmark.triangle.fill'),
    'Keep macOS free of byte-size warnings, warn only at >=95% overall capacity, and preserve iOS byte-budget visibility when sizeLimit > 0',
  );
  check(
    'Applied Rules sheet separates Safari Content Blockers and SafeGuard Extension with accurate slot copy',
    contentView.includes('Label("Applied Rules"')
      && contentView.includes('sectionCaption("Safari Content Blockers")')
      && contentView.includes('sectionCaption("SafeGuard Extension")')
      && !contentView.includes('fills as few as it can'),
    'Keep Applied Rules split by engine and remove stale "fills as few as it can" slot packing copy',
  );
  check(
    'Applied Rules sectionCaption uses natural case instead of all-caps',
    !contentView.includes('private func sectionCaption(_ title: LocalizedStringKey) -> some View {\n        Text(title)\n            .font(.caption.weight(.semibold))\n            .foregroundStyle(.secondary)\n            .textCase(.uppercase)'),
    'Remove .textCase(.uppercase) from RuleCapacityPopoverView.sectionCaption so headers keep natural casing',
  );
  for (const dir of readdirSync(resolve(root, 'SafeGuard')).filter((d) => d.endsWith('.lproj'))) {
    const loc = read(`SafeGuard/${dir}/Localizable.strings`);
    for (const key of [
      '"Applied Rules" =',
      '"Safari Content Blockers" =',
      '"SafeGuard Extension" =',
      '"Scripts & Advanced CSS" =',
      '"No rule limit" =',
    ]) {
      check(
        `${dir} localizes ${key}`,
        loc.includes(key),
        `Missing ${key} in SafeGuard/${dir}/Localizable.strings`,
      );
    }
  }
}

// 8. Cross-tab stat card geometry parity, sheet chrome consistency, and CopyURLButton style
{
  const statCard = read('SafeGuard/StatCard.swift');
  check(
    'StatCard omits bottom capacity meter bar so card spacing and height stay uniform across tabs',
    !statCard.includes('struct Meter') && !statCard.includes('RuleTypeCapacityBar('),
    'Keep StatCard free of the bottom meter bar so Filters, Userscripts, and Settings cards share one balanced height',
  );
  check(
    'StatCard omits active highlight fill and border so corners are never clipped',
    !statCard.includes('cardShape.strokeBorder(Color.accentColor')
      && !statCard.includes('cardShape.fill(Color.accentColor.opacity('),
    'Remove the active blue fill/stroke highlight from StatCard',
  );

  const credits = read('SafeGuard/BuiltInFilterCredits.swift');
  check(
    'BuiltInFilterCredits capitalizes EasyList Team',
    credits.includes('"EasyList Team"') && !credits.includes('"EasyList team"'),
    'Capitalize "EasyList Team" in BuiltInFilterCredits.swift',
  );

  const macList = read('SafeGuard/MacReorderableList.swift');
  const contentView = read('SafeGuard/ContentView.swift');
  const userScripts = read('SafeGuard/UserScriptManagerView.swift');
  check(
    'Filters and Userscripts context menus use the same Fallbacks icon',
    contentView.includes('Label("Fallbacks", systemImage: "point.topleft.down.curvedto.point.bottomright.up")')
      && userScripts.includes('Label("Fallbacks", systemImage: "point.topleft.down.curvedto.point.bottomright.up")'),
    'Keep the Fallbacks context menu icon identical across Filters and Userscripts',
  );
  check(
    'macOS Filters and Userscripts align stat cards and list cards to grouped Form 20pt margins',
    contentView.includes('statsCardsView.padding(.horizontal, 20).padding(.top, 20)')
      && userScripts.includes('statsCardsView.padding(.horizontal, 20).padding(.top, 20)')
      && macList.includes('.padding(.horizontal, 20)'),
    'Match MacReorderableList horizontal/top insets to macOS grouped Form 20pt margins',
  );

  const sheetDS = read('SafeGuard/SheetDesignSystem.swift');
  const redirects = read('SafeGuard/RegexRedirectsView.swift');
  check(
    'Regex redirects auto-save without a redundant apply button or unconfirmed Safari success',
    !redirects.includes('"Apply Now"') && !redirects.includes('"Applied to Safari"')
      && redirects.includes('Label("Saved", systemImage: "checkmark")')
      && redirects.includes('.task(id: syncStatus)') && redirects.includes('!Task.isCancelled')
      && redirects.includes('Button("Retry")') && redirects.includes('Button("Apply Changes")'),
    'Offer retry for a failed save and keep the separate action for unapplied filter changes',
  );
  const redirectList = redirects.slice(redirects.indexOf('SettingsPage {'), redirects.indexOf('.pageTitle("Regex Redirects")'));
  check(
    'Redirect save feedback stays in the shared header for empty lists and searches',
    redirectList.match(/\bSection \{/g)?.length === 1
      && redirectList.indexOf('} header: {') > redirectList.indexOf('Text("No Matching Redirects")')
      && redirectList.indexOf('Label("Saved"') > redirectList.indexOf('} header: {'),
  );
  const siteOverrides = read('SafeGuard/SiteOverridesView.swift');
  check(
    'Edit Redirect and Add Site Override use FormActionSheet for consistent macOS sheet chrome',
    sheetDS.includes('struct FormActionSheet')
      && redirects.includes('FormActionSheet(')
      && siteOverrides.includes('FormActionSheet('),
    'Use FormActionSheet so macOS edit/add sheets avoid NavigationStack leading title gap and bottom toolbar divider',
  );

  const contentInfo = read('SafeGuard/ContentInfoMetadata.swift');
  const filterInfo = read('SafeGuard/FilterInfoView.swift');
  const appTabView = read('SafeGuard/AppTabView.swift');
  const settingsView = read('SafeGuard/SettingsView.swift');
  check(
    'PauseBlockingBanner floats as a bottom Liquid Glass accessory instead of a top bar banner',
    contentView.includes('isBottomAccessoryEnabled: showBottomAccessory')
      && contentView.includes('if showPausedBottomAccessory {')
      && appTabView.includes('MacBottomAccessoryCompat')
      && appTabView.includes('.glassEffect(.regular, in: .capsule)')
      && !settingsView.includes('.topBarCompat(isVisible: filterManager.isBlockingPaused)'),
    'Mount PauseBlockingBanner via AppTabView bottom accessory on iOS and macOS instead of top bars',
  );
  check(
    'CopyURLButton uses Liquid Glass circle on OS 26+ and filled circle fallback instead of outline ring',
    contentInfo.includes('.buttonStyle(.glass)')
      && contentInfo.includes('.buttonBorderShape(.circle)')
      && !contentInfo.includes('.strokeBorder(Color.secondary.opacity(0.35)'),
    'Style icon-only CopyURLButton with Liquid Glass circle on OS 26+ and subtle filled circle fallback',
  );
  check(
    'Info popovers always enable scroll bounce for consistent rebound behavior',
    sheetDS.includes('.scrollBounceAlwaysCompat()')
      && !sheetDS.includes('.scrollBounceBasedOnSizeCompat()'),
    'Use scrollBounceAlwaysCompat() in InfoSheetContainer so scrolling always rebounds',
  );
  check(
    'Info popover page picker uses shared full-width Liquid Glass InfoSheetTabPicker on macOS',
    sheetDS.includes('struct InfoSheetTabPicker')
      && sheetDS.includes('GlassEffectContainer(')
      && sheetDS.includes('.glassEffect(.regular.interactive(), in: .capsule)')
      && filterInfo.includes('InfoSheetTabPicker(')
      && userScripts.includes('InfoSheetTabPicker('),
    'Use InfoSheetTabPicker in FilterInfoView and UserScriptManagerView for full-width Liquid Glass segmented pages on macOS',
  );

  // Full-screen/sheet-level .confirmationDialog anchors its iPadOS popover to the entire container,
  // collapsing the dialog into an untappable sliver behind the top tab bar.
  for (const rel of ['SafeGuard/SettingsView.swift', 'SafeGuard/BasicExtrasView.swift', 'SafeGuard/SponsorBlockTransferView.swift']) {
    const src = read(rel);
    check(
      `${rel} uses .alert instead of container-level .confirmationDialog`,
      !src.includes('.confirmationDialog('),
      `Replace container-level .confirmationDialog in ${rel} with .alert so iPadOS does not collapse the popover into the top bar`,
    );
  }
}

if (failures.length > 0) {
  console.error(`Design-engineering verifier failed (${failures.length} checks):`);
  for (const f of failures) console.error(`  - ${f}`);
  process.exit(1);
}
console.log('Design-engineering verifier passed (all invariants satisfied).');
