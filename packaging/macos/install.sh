#!/bin/bash
# SPDX-License-Identifier: MIT
# Skydive for All on a Mac, for the current user. It connects to nothing, and needs neither sudo nor your password.
set -euo pipefail
umask 077
export PATH=/usr/bin:/bin:/usr/sbin:/sbin LC_ALL=C

APP='Skydive for All'
ID='io.github.harold15000.skydive-for-all'
APPLICATIONS='/Applications'
DATA="$HOME/.local/share/skydive-for-all"
work='' fresh='' terminal='' target='' keychains=()

stop() {
  printf 'Install stopped: %s.\n' "$*" >&2
  exit 1
}

# However this ends, the terminal shows again what is typed, the list of keychains is the one there was, the app that was
# installed is in its place, and no temporary copy stays.
tidy() {
  [ -z "$terminal" ] || stty "$terminal" 2>/dev/null </dev/tty || true
  restore_keychains
  [ -z "$fresh" ] || rm -rf "$fresh" || true
  if [ -n "$work" ] && [ -e "$work/old.app" ] && [ ! -e "$target" ] && ! mv "$work/old.app" "$target"; then
    printf 'The app you had is in %s\n' "$work/old.app" >&2
    return
  fi
  [ -z "$work" ] || rm -rf "$work" || true
}

restore_keychains() {
  [ ${#keychains[@]} -eq 0 ] || security list-keychains -d user -s "${keychains[@]}" || true
  keychains=()
}

identifier() { plutil -extract CFBundleIdentifier raw -o - "$1/Contents/Info.plist" 2>/dev/null || true; }

identity() { security find-identity -p codesigning "$1" 2>/dev/null | grep -oE '[0-9A-F]{40}' | head -n 1 || true; }

# macOS gives permissions to a signature. The one in the download changes with each version, so every update would ask
# for them again. That is why the app is signed here, with a certificate that is made the first time and never leaves
# this Mac. It has a keychain of its own, in the data folder: it is not trusted for anything, and yours are not touched.
sign() {
  local app="$1" folder="$DATA/signing" keychain password once line id
  keychain="$folder/signing.keychain-db"
  mkdir -p "$folder" || return 1
  [ -s "$folder/password" ] || openssl rand -hex 24 > "$folder/password" || return 1
  password=$(cat "$folder/password") || return 1

  # codesign only looks in the keychains of this list, and creating one adds it. The list is put back after signing.
  while IFS= read -r line; do
    line=${line#*\"}
    line=${line%\"*}
    [ -z "$line" ] || [ "$line" = "$keychain" ] || keychains+=("$line")
  done < <(security list-keychains -d user)
  [ ${#keychains[@]} -gt 0 ] || return 1

  [ -f "$keychain" ] || security create-keychain -p "$password" "$keychain" || return 1
  # In this order: with it locked, as after a restart, macOS would ask for its password to change the settings.
  security unlock-keychain -p "$password" "$keychain" || return 1
  security set-keychain-settings "$keychain" || return 1
  security list-keychains -d user -s "${keychains[@]}" "$keychain" || return 1

  id=$(identity "$keychain")
  if [ -z "$id" ]; then
    fresh=$(mktemp -d "$folder/new-XXXXXX") || return 1
    printf '%s\n' '[req]' 'distinguished_name = dn' 'x509_extensions = ext' 'prompt = no' \
      '[dn]' "CN = $APP (this Mac)" '[ext]' 'basicConstraints = critical, CA:false' \
      'keyUsage = critical, digitalSignature' 'extendedKeyUsage = critical, codeSigning' > "$fresh/new.cnf"
    once=$(openssl rand -hex 16) || return 1
    openssl req -x509 -newkey rsa:2048 -nodes -days 3650 -config "$fresh/new.cnf" \
      -keyout "$fresh/key.pem" -out "$fresh/certificate.pem" 2>/dev/null || return 1
    openssl pkcs12 -export -inkey "$fresh/key.pem" -in "$fresh/certificate.pem" -name "$APP (this Mac)" \
      -out "$fresh/both.p12" -passout "pass:$once" || return 1
    # Only codesign may use the key.
    security import "$fresh/both.p12" -k "$keychain" -P "$once" -T /usr/bin/codesign >/dev/null || return 1
    security set-key-partition-list -S apple-tool:,apple:,codesign: -s -k "$password" "$keychain" >/dev/null || return 1
    rm -rf "$fresh"
    fresh=''
    id=$(identity "$keychain")
    [ -n "$id" ] || return 1
  fi
  codesign --force --timestamp=none --sign "$id" --keychain "$keychain" "$app" 2>/dev/null &&
    codesign --verify --strict "$app" 2>/dev/null
}

# A copy without the marks of a download, that any user of the Mac can open and only this one can change.
copy() {
  rm -rf "$2"
  ditto "$1" "$2"
  xattr -cr "$2"
  chmod -R u+rwX,go+rX,go-w "$2"
}

# The key is typed hidden: it is never shown, passed as an argument to a program, or tried online.
add_key() {
  local key="$DATA/key.txt" typed=''
  if [ -e "$key" ] || [ -L "$key" ]; then
    echo 'Kept your existing key.'
    return
  fi
  if ! [ -t 0 ]; then
    echo 'There is no terminal to ask for your OpenAI API key. Run this again in one to add it.'
    return
  fi
  echo 'An OpenAI API key is needed to use the app: https://platform.openai.com/api-keys'
  # Hidden before asking: `read -s` asks first, and what is pasted at that moment would be seen.
  terminal=$(stty -g)
  stty -echo
  printf 'Paste it here and press Return (it stays hidden; Return alone skips): '
  IFS= read -r typed || true
  stty "$terminal"
  terminal=''
  echo
  if [ -z "$typed" ]; then
    echo 'No key saved. Run this again to add it.'
    return
  fi
  case "$typed" in
    *[!!-~]*) stop 'the key was not saved, it has spaces or symbols that no key has' ;;
  esac
  (set -C && printf '%s\n' "$typed" > "$key") 2>/dev/null || stop "could not write $key"
  echo 'Saved your key. Only your user can read it.'
}

main() {
  local here new folder
  [ $# -eq 0 ] || { [ $# -eq 1 ] && [ "$1" = --no-key ]; } || stop 'usage: ./install.sh [--no-key]'
  [ "$(uname -s)" = Darwin ] || stop 'this is the package for macOS'
  [ "$(id -u)" -ne 0 ] || stop 'run it as your normal user'
  [ "$(sysctl -n hw.optional.arm64 2>/dev/null)" = 1 ] || stop 'it needs a Mac with Apple silicon (M1 or later)'
  [ "$(sw_vers -productVersion | cut -d. -f1)" -ge 14 ] || stop 'it needs macOS 14 or later'

  here=$(cd "$(dirname "$0")" && pwd -P)
  new="$here/$APP.app"
  [ -d "$new" ] && [ ! -L "$new" ] || stop "extract the whole download first, $APP.app is missing"
  [ "$(identifier "$new")" = "$ID" ] && codesign --verify --strict "$new" 2>/dev/null ||
    stop 'the app of this download is damaged, download it again'

  # Where it already is; otherwise with the other apps, or in those of the user if they cannot write there.
  if [ -e "$APPLICATIONS/$APP.app" ] || { [ -w "$APPLICATIONS" ] && [ ! -e "$HOME/Applications/$APP.app" ]; }; then
    folder=$APPLICATIONS
  else
    folder="$HOME/Applications"
    mkdir -p "$folder"
  fi
  target="$folder/$APP.app"
  if [ -e "$target" ] || [ -L "$target" ]; then
    [ ! -L "$target" ] && [ "$(identifier "$target")" = "$ID" ] || stop "$target is another app"
    ! pgrep -u "$(id -u)" -x skydive-for-all >/dev/null || stop "$APP is open. Quit it from its menu, or with: killall skydive-for-all. Then run this again"
  fi
  [ ! -L "$DATA" ] || stop "$DATA is a link"
  mkdir -p "$DATA"
  [ -O "$DATA" ] || stop "$DATA is not yours"
  chmod 700 "$DATA"

  trap tidy EXIT
  trap 'exit 130' INT TERM HUP
  work=$(mktemp -d "$folder/.skydive-XXXXXX") || stop "could not write in $folder"
  copy "$new" "$work/$APP.app"
  if ! sign "$work/$APP.app"; then
    copy "$new" "$work/$APP.app"
    echo 'Could not make a certificate for this Mac: after each update, macOS will ask for the permissions again.'
  fi
  restore_keychains
  if [ -e "$target" ]; then
    mv "$target" "$work/old.app" 2>/dev/null ||
      stop 'macOS did not let the terminal replace the app. Allow it in System Settings, Privacy & Security, App Management, and run this again'
  fi
  mv "$work/$APP.app" "$target" || stop "could not write in $folder"
  echo "Installed $target"
  [ $# -eq 1 ] || add_key

  cat <<END

To finish, open $APP from Applications. macOS asks for two permissions: Accessibility, to use the mouse and
the keyboard, and Screen Recording, to see the screen. Turn both on, and the app starts by itself. Choose
Allow when macOS asks once more about the screen, and about the microphone the first time you talk.
Then hold the right Command key, say what you want, and release it.
END
}

main "$@"
