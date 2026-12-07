#!/bin/sh
# Terminus SSH_ASKPASS helper — prints the sealed password file.
if [ -z "$TERMINUS_SSH_ASKPASS_FILE" ] || [ ! -f "$TERMINUS_SSH_ASKPASS_FILE" ]; then
  exit 1
fi

# A ProxyJump `ssh` inherits this helper: the saved secret is not for it. When
# the prompt says who is asking, it must be the host the tab was opened on.
asked=
case "$1" in
  "("*"@"*") "*) asked=${1#"("}; asked=${asked%%") "*} ;;
  *"@"*"'s password: ") asked=${1%"'s password: "} ;;
esac
if [ -n "$asked" ] && [ -n "$TERMINUS_SSH_ASKPASS_FOR" ]; then
  lower() { printf '%s' "$1" | tr '[:upper:]' '[:lower:]'; }
  want=$TERMINUS_SSH_ASKPASS_FOR
  case "$want" in
    *"@"*) [ "${asked%@*}" = "${want%@*}" ] || exit 1 ;;
  esac
  host=$(lower "${asked##*@}")
  if [ "$host" != "$(lower "${want##*@}")" ]; then
    # `ssh` names the host after its config (HostName, or HostKeyAlias), which
    # may differ from what was typed.
    ssh -G -p "${TERMINUS_SSH_ASKPASS_PORT:-22}" -- "$want" 2>/dev/null |
      awk '$1 == "hostname" || $1 == "hostkeyalias" { print $2 }' |
      tr '[:upper:]' '[:lower:]' | grep -Fqx -- "$host" || exit 1
  fi
fi
cat "$TERMINUS_SSH_ASKPASS_FILE"
