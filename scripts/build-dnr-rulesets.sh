#!/bin/bash
# Compiles every catalog list to a declarativeNetRequest ruleset bundled with
# the SafeGuard extension, for lists that do not fit the one content blocker.
#
# Usage: scripts/build-dnr-rulesets.sh PRODUCTS_DIR
#   PRODUCTS_DIR holds a built SafeGuardCore.framework (and its include/).
#
# Writes SafeGuard Extension/Resources/rulesets/*.json, lists them in the
# extension manifest, and writes SafeGuardCore/Resources/dnr-rulesets.json.
# The release script restores the committed manifest and index afterwards.
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
PRODUCTS="$1"
RESOURCES="$ROOT/SafeGuard Extension/Resources"
OUT="$RESOURCES/rulesets"
INDEX="$ROOT/SafeGuardCore/Resources/dnr-rulesets.json"
WORK="$(mktemp -d)"
trap 'rm -rf "$WORK"' EXIT

echo "==> Building the filter engine CLI"
(cd "$ROOT/Packages/filter-engine" && cargo build --release --bin wbe --quiet)
WBE="$ROOT/Packages/filter-engine/target/release/wbe"

echo "==> Building the catalog fetcher"
cd "$ROOT"
swiftc -parse-as-library -O \
  -F "$PRODUCTS" -I "$PRODUCTS" -I "$PRODUCTS/include" -L "$PRODUCTS" \
  -framework SafeGuardCore -Xlinker -rpath -Xlinker "$PRODUCTS" \
  scripts/fetch_catalog_lists.swift \
  SafeGuard/FilterListSetup.swift \
  SafeGuard/AnnoyanceTopic.swift \
  SafeGuard/FilterListLoader.swift \
  SafeGuard/LocalizationHelpers.swift \
  SafeGuard/ConcurrentLogManager.swift \
  SafeGuard/LogTimeZone.swift \
  SafeGuard/FilterListPresentation.swift \
  SafeGuard/ListDisplayOrder.swift \
  SafeGuard/ContentRowMetadata.swift \
  SafeGuard/LiquidGlassDesignSystem.swift \
  SafeGuard/Haptics.swift \
  SafeGuard/SwiftUICompatibility.swift \
  SafeGuard/FilterListDuplicates.swift \
  SafeGuard/ApplyFilterConfiguration.swift \
  SafeGuard/ApplyChangesViewModel.swift \
  SafeGuard/SafariExtensionSetupSupport.swift \
  SafeGuard/AppMode.swift \
  SafeGuard/BasicBundle.swift \
  SafeGuard/FilterCategorySupport.swift \
  SafeGuard/SafariHealth.swift \
  SafeGuard/AdGuardSyntaxHighlighter.swift \
  -o "$WORK/fetch"

echo "==> Downloading catalog lists"
"$WORK/fetch" "$WORK/src"

echo "==> Compiling rulesets"
find "$OUT" -name "list-*.json" -delete
mkdir -p "$OUT"
python3 - "$WBE" "$WORK/src" "$OUT" "$INDEX" "$RESOURCES/manifest.json" <<'PY'
import json, subprocess, sys
wbe, src, out, index_path, manifest_path = sys.argv[1:]
lists = {}
for line in open(f"{src}/catalog.tsv", encoding="utf-8"):
    line = line.rstrip("\n")
    if not line:
        continue
    rid, url, name = line.split("\t", 2)
    with open(f"{out}/{rid}.json", "w", encoding="utf-8") as rules:
        run = subprocess.run([wbe, "dnr", "--safari", "26.0", f"{src}/{rid}.txt"],
                             stdout=rules, stderr=subprocess.PIPE, check=True)
    count = json.loads(run.stderr.decode().strip().splitlines()[-1])["rules"]
    if count == 0:
        subprocess.run(["rm", f"{out}/{rid}.json"], check=True)
        continue
    lists[url] = {"id": rid, "rules": count}
    print(f"{count:>8}  {name}")
with open(index_path, "w", encoding="utf-8") as f:
    json.dump({"lists": lists}, f, indent=1, sort_keys=True)
    f.write("\n")
manifest = json.load(open(manifest_path, encoding="utf-8"))
resources = [r for r in manifest["declarative_net_request"]["rule_resources"] if not r["id"].startswith("list-")]
for entry in sorted(lists.values(), key=lambda e: e["id"]):
    resources.append({"id": entry["id"], "enabled": False, "path": f"rulesets/{entry['id']}.json"})
manifest["declarative_net_request"]["rule_resources"] = resources
with open(manifest_path, "w", encoding="utf-8") as f:
    json.dump(manifest, f, indent=4, ensure_ascii=False)
    f.write("\n")
print(f"{len(lists)} rulesets, {sum(e['rules'] for e in lists.values())} rules")
PY
