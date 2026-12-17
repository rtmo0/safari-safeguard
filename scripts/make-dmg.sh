#!/usr/bin/env bash
# Makes the installer disk image for a release:
#
#   scripts/make-dmg.sh VERSION APP OUTPUT.dmg
#
# Inside: SafeGuard.app, a link to Applications, "Снять карантин.command"
# (removes the download quarantine from the installed copy and opens it) and
# "Прочитай меня.txt". The builds are signed for development, not notarized,
# so macOS blocks them after a download until the quarantine is gone.
set -euo pipefail

VERSION="${1:?version}"
APP="${2:?path to SafeGuard.app}"
DMG="${3:?output .dmg}"
[[ -d "$APP" ]] || { echo "error: no app at $APP" >&2; exit 1; }

STAGE="$(mktemp -d)"
trap 'rm -rf "$STAGE"' EXIT

ditto "$APP" "$STAGE/SafeGuard.app"
ln -s /Applications "$STAGE/Applications"

COMMAND="$STAGE/Снять карантин.command"
cat > "$COMMAND" <<'EOF'
#!/bin/sh
# SafeGuard: снимает карантин загрузки, чтобы macOS разрешила открыть приложение.
APP="/Applications/SafeGuard.app"
echo "SafeGuard: снимаю карантин с $APP"
if [ ! -d "$APP" ]; then
    echo
    echo "Приложения нет в «Программах»."
    echo "Сначала перетащите SafeGuard.app на папку Applications в этом окне, затем запустите эту команду снова."
    echo
    echo "Нажмите Return, чтобы закрыть."
    read -r _
    exit 1
fi
xattr -dr com.apple.quarantine "$APP"
echo "Готово. Открываю SafeGuard…"
open "$APP"
echo
echo "Затем включите расширения SafeGuard в Safari → Настройки → Расширения."
echo "Окно Терминала можно закрыть."
EOF
chmod 755 "$COMMAND"

cat > "$STAGE/Прочитай меня.txt" <<EOF
SafeGuard $VERSION

Установка

1. Перетащите SafeGuard.app на папку Applications в этом окне.

2. Снимите карантин. Сборки подписаны сертификатом разработчика, но не нотаризованы,
   поэтому macOS блокирует их после загрузки из интернета. Сделайте одно из двух:

   • Откройте Терминал и выполните:

         xattr -dr com.apple.quarantine /Applications/SafeGuard.app

   • Или запустите «Снять карантин.command» из этого окна. Сам файл тоже пришёл
     из интернета, поэтому macOS может его не открыть: тогда нажмите на нём
     правой кнопкой → «Открыть» → «Открыть», либо разрешите его в
     «Системные настройки → Конфиденциальность и безопасность → Всё равно открыть».

3. Запустите SafeGuard и включите его расширения в Safari → Настройки → Расширения.
   SafeGuard работает в фоне без отдельного окна и значка в Dock.

4. Нажмите значок SafeGuard на панели Safari и выберите «Фильтры».
   При первой установке выберите списки и нажмите «Применить фильтры».
   Остальные разделы доступны на этой же вкладке Safari.

Дальше приложение обновляется само (Sparkle), карантин снимать больше не нужно.

https://github.com/rtmo0/safari-safeguard
EOF

rm -f "$DMG"
hdiutil create -quiet -volname "SafeGuard $VERSION" -srcfolder "$STAGE" -fs HFS+ -format UDZO -imagekey zlib-level=9 "$DMG"
hdiutil verify -quiet "$DMG"
echo "$DMG"
