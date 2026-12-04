#!/bin/sh
# Publish dng to npm with the token from .env (NPM_TOKEN=...): platform packages first, then the main package.
# --tag latest is explicit because npm refuses prerelease versions (x.y.z-alpha.n) without a tag.
set -e
cd "$(dirname "$0")"
set -a; . ./.env; set +a
[ -n "$NPM_TOKEN" ] || { echo "NPM_TOKEN is empty in $(pwd)/.env"; exit 1; }
./pack.sh
rc="$(pwd)/.npmrc"
printf '%s\n' '//registry.npmjs.org/:_authToken=${NPM_TOKEN}' > "$rc" # npm expands ${NPM_TOKEN} itself
# Accounts with 2FA on publish need a one-time password unless the token bypasses 2FA. Asked only
# after packing, so the 30-second code is still valid; NPM_OTP=123456 works for non-interactive runs.
if [ -z "$NPM_OTP" ] && [ -t 0 ]; then
  printf "npm one-time password (empty if the token bypasses 2FA): "
  read -r NPM_OTP
fi
otp=${NPM_OTP:+--otp=$NPM_OTP}
(cd dng-win32-x64 && npm publish --tag latest --userconfig "$rc" $otp)
(cd dng-linux-x64 && npm publish --tag latest --userconfig "$rc" $otp)
(cd dng && npm publish --tag latest --userconfig "$rc" $otp)
