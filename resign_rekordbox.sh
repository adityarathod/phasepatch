#!/bin/bash

set -euo pipefail
umask 077

APP='/Applications/rekordbox 7/rekordbox.app'
ENTITLEMENT='com\.apple\.security\.get-task-allow'
WORK=''
STAGE=''
SUCCESS=0

fail() {
    echo "error: $*" >&2
    exit 1
}

cleanup() {
    local status=$?
    trap - EXIT HUP INT TERM
    # Inspect paths, not flags: a signal may arrive immediately after a move.
    if [[ -n "$STAGE" ]]; then
        if sudo test -d "$STAGE/original.app"; then
            if [[ "$SUCCESS" -eq 0 ]]; then
                echo 'restoring the original app...' >&2
                if { [[ ! -e "$APP" ]] || sudo mv "$APP" "$STAGE/failed.app"; } &&
                    sudo mv "$STAGE/original.app" "$APP"; then
                    sudo rm -rf "$STAGE" || true
                else
                    echo "automatic restore failed; original retained at: $STAGE/original.app" >&2
                    status=1
                fi
            else
                echo "original backup retained at: $STAGE/original.app"
            fi
        else
            sudo rm -rf "$STAGE" || true
        fi
    fi
    [[ -z "$WORK" ]] || rm -rf "$WORK"
    exit "$status"
}
trap cleanup EXIT
trap 'exit 129' HUP
trap 'exit 130' INT
trap 'exit 143' TERM

ensure_stopped() {
    local status=0
    pgrep -x rekordbox >/dev/null || status=$?
    case "$status" in
        0) fail 'quit rekordbox before re-signing.' ;;
        1) ;;
        *) fail 'could not check whether rekordbox is running.' ;;
    esac
}

validate_plist() {
    [[ -s "$1" ]] && plutil -lint "$1" >/dev/null
}

verify_entitlement() {
    local value
    validate_plist "$1" &&
        value=$(plutil -extract "$ENTITLEMENT" raw -expect bool "$1") &&
        [[ "$value" == true ]]
}

[[ -d "$APP" && ! -L "$APP" ]] || fail "app missing or symlinked: $APP"
WORK=$(mktemp -d "${TMPDIR:-/tmp}/rekordbox-resign.XXXXXX")

# Explicit XML is required for plist tools. Never treat empty output as success.
if ! codesign -d --entitlements - --xml "$APP" > "$WORK/entitlements.plist" ||
    ! validate_plist "$WORK/entitlements.plist"; then
    fail 'could not extract valid entitlements. repair/reinstall rekordbox first; the app has not been changed.'
fi

# Escaped dots address a literal key. Replace also inserts a missing key and
# corrects an existing false value without modifying nested dictionaries.
plutil -replace "$ENTITLEMENT" -bool YES "$WORK/entitlements.plist"
verify_entitlement "$WORK/entitlements.plist" || fail 'could not set get-task-allow to boolean true.'
ensure_stopped

echo 'this replaces the vendor signature with an ad-hoc signature and enables debugger access.'
echo 'macos may block launching the modified app. an original backup will be retained.'
read -r -p 'continue? (y/n) ' REPLY
[[ "$REPLY" =~ ^[Yy]$ ]] || { echo 'cancelled.'; exit 0; }

sudo -v
# Stage beside the app so the final moves stay on the same filesystem.
STAGE=$(sudo mktemp -d "${APP%/*}/.rekordbox-resign.XXXXXX")
sudo ditto "$APP" "$STAGE/rekordbox.app"

# Sign only the outer app: preserve nested components' individual entitlements.
# --force replaces its signature without first leaving an unsigned app behind.
sudo codesign --force --sign - --entitlements "$WORK/entitlements.plist" "$STAGE/rekordbox.app"
sudo codesign --verify --deep --strict --verbose=2 "$STAGE/rekordbox.app"
sudo codesign -d --entitlements - --xml "$STAGE/rekordbox.app" > "$WORK/signed.plist"
verify_entitlement "$WORK/signed.plist" || fail 'signed copy does not have boolean get-task-allow=true.'
plutil -convert xml1 "$WORK/entitlements.plist"
plutil -convert xml1 "$WORK/signed.plist"
cmp -s "$WORK/entitlements.plist" "$WORK/signed.plist" || fail 'signed entitlements differ from the requested entitlements.'

ensure_stopped
sudo mv "$APP" "$STAGE/original.app"
sudo mv "$STAGE/rekordbox.app" "$APP"
sudo codesign --verify --deep --strict --verbose=2 "$APP"
SUCCESS=1

echo 'done: signature verified and get-task-allow is boolean true.'
echo 'gatekeeper assessment (separate from signature validity):'
if ! spctl -a -vv "$APP"; then
    echo 'gatekeeper did not accept the app; ad-hoc signing does not provide vendor notarization.'
fi
