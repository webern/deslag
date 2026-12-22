#!/usr/bin/env bash
# We delve in a whole-line comment.
# shellcheck disable=SC2034 # We delve in a directive.
set -euo pipefail

url="https://example.com/ # delve" # We delve after a command.
name=${url# delve }
echo 'We # delve in a string' "$( # We delve in a string's commands.
  basename "${name#*/}" # delve
)"

cat <<EOT
# We delve in a here-document.
EOT

case $name in # We delve in a case.
  (delve | '# delve') echo "delve" ;;
esac
