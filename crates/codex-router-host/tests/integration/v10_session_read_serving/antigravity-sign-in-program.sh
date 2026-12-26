#!/bin/sh
# Signed in as whoever `person` names in the account's folder, or as the first person.
case "$*" in
"login --no-browser")
    echo 'https://accounts.google.com/o/oauth2/auth?state=again-fixture'
    read -r code
    [ "$code" = again-fixture ] || exit 2
    if kill -0 "$(cat '@ROOT@/last-program')" 2>/dev/null; then
        echo running >> '@ROOT@/worker-at-sign-in'
    else
        echo gone >> '@ROOT@/worker-at-sign-in'
    fi
    cp '@ROOT@/next-person' "$HOME/person" ;;
"login --status")
    echo "Signed in as $(cat "$HOME/person" 2>/dev/null || echo first) (Google OAuth)" ;;
"usage --json")
    echo '{"groups":[{"buckets":[{"id":"gemini-weekly","window":"weekly","remaining_fraction":1}]}]}' ;;
*) exec '@NODE@' '@PROGRAM@' "$@" ;;
esac
