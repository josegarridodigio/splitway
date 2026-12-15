#!/bin/bash
# Keeps the translations of the extension in step with its texts.
#
#   scripts/translations.sh update   extract the texts and merge them into each language
#   scripts/translations.sh check    fail if a text is missing, fuzzy or out of date
set -euo pipefail
cd "$(dirname "$0")/../extension"

extract() {
    find . -name '*.js' -not -path './node_modules/*' -not -path './tests/*' -not -name 'eslint.config.js' |
        LC_ALL=C sort |
        xgettext --files-from=- --language=JavaScript --from-code=UTF-8 --add-location=file \
            --keyword=_ --keyword=ngettext:1,2 --keyword=pgettext:1c,2 --package-name=splitway \
            --copyright-holder='Jose Antonio Garrido' --output=- |
        sed '/^"POT-Creation-Date:/d'
}

case ${1:-} in
update)
    extract >po/splitway.pot
    while read -r language; do
        msgmerge --quiet --update --backup=none --no-fuzzy-matching "po/$language.po" po/splitway.pot
    done <po/LINGUAS
    ;;
check)
    if ! extract | diff -u po/splitway.pot - >/dev/null; then
        echo "po/splitway.pot is out of date: run scripts/translations.sh update" >&2
        exit 1
    fi
    while read -r language; do
        # Also checks that every %s and %d survives the translation.
        msgfmt --check --output-file=/dev/null "po/$language.po"
        missing=$(msgattrib --untranslated --no-wrap "po/$language.po"; msgattrib --only-fuzzy --no-wrap "po/$language.po")
        if [ -n "$missing" ]; then
            echo "po/$language.po lacks translations:" >&2
            echo "$missing" | grep '^msgid' >&2
            exit 1
        fi
    done <po/LINGUAS
    ;;
*)
    echo "usage: $0 update|check" >&2
    exit 2
    ;;
esac
