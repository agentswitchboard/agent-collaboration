#!/bin/sh
# Signed in as whoever `person` names in the account's folder, or as the first person.
case "$*" in
"auth login --claudeai")
    echo 'https://claude.ai/oauth/authorize?state=again-fixture'
    read -r code
    [ "$code" = again-fixture ] || exit 2
    if kill -0 "$(cat '@ROOT@/last-program')" 2>/dev/null; then
        echo running >> '@ROOT@/worker-at-sign-in'
    else
        echo gone >> '@ROOT@/worker-at-sign-in'
    fi
    cp '@ROOT@/next-person' "$CLAUDE_CONFIG_DIR/person" ;;
"auth status --json")
    person=$(cat "$CLAUDE_CONFIG_DIR/person" 2>/dev/null || echo first)
    printf '{"loggedIn":true,"authMethod":"claudeai","apiProvider":"firstParty","orgId":"%s"}\n' "$person" ;;
esac
