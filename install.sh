#!/bin/sh
# Installs Twominal from its GitHub release, on macOS or Linux:
#
#   curl -fsSL https://github.com/two-net/twominal/releases/latest/download/install.sh | sh
#
# A release can be named, as in `| sh -s -- v0.1.0`. In place of a store's checks, the script
# checks what it downloads against the release's SHA256SUMS.
#
# macOS: the app goes into /Applications, or into ~/Applications when /Applications is not
# writable. Twominal is signed ad hoc, without a Developer ID, so macOS refuses to open a copy
# downloaded with a browser. Files curl downloads are not quarantined, so macOS opens this copy,
# and the script checks the app against its signature.
#
# Linux (x86-64): the .deb goes in with apt, the .rpm with dnf or zypper, both through sudo, so
# the system's package manager brings in WebKitGTK and can remove Twominal again. Elsewhere, or
# with TWOMINAL_PACKAGE=appimage, the AppImage goes into ~/.local/bin as `twominal`, for the
# user alone.

set -eu

repo="two-net/twominal"

fail() {
    printf 'Twominal install: %s\n' "$*" >&2
    exit 1
}

# Downloads release file $1 into $tmp, and checks it against SHA256SUMS.
fetch() {
    printf 'Downloading %s\n' "$url/$1"
    curl -fsSL --proto '=https' --tlsv1.2 -o "$tmp/$1" "$url/$1" ||
        fail "could not download $url/$1"
    if [ ! -f "$tmp/SHA256SUMS" ]; then
        curl -fsSL --proto '=https' --tlsv1.2 -o "$tmp/SHA256SUMS" "$url/SHA256SUMS" ||
            fail "could not download $url/SHA256SUMS"
    fi
    grep " $1\$" "$tmp/SHA256SUMS" > "$tmp/sum" || fail "SHA256SUMS has no checksum for $1."
    if command -v sha256sum >/dev/null 2>&1; then
        (cd "$tmp" && sha256sum -c --status sum)
    else
        (cd "$tmp" && shasum -a 256 -c -s sum)
    fi || fail "$1 does not match its SHA-256 checksum."
}

# Runs a command as root: itself when root already, else through sudo.
as_root() {
    if [ "$(id -u)" -eq 0 ]; then
        "$@"
    elif command -v sudo >/dev/null 2>&1; then
        sudo "$@"
    else
        fail "installing a package needs root, and sudo is not here. Try TWOMINAL_PACKAGE=appimage."
    fi
}

install_macos() {
    os=$(sw_vers -productVersion)
    [ "${os%%.*}" -ge 26 ] || fail "Twominal needs macOS 26 or later, and this Mac has $os."
    if [ -w /Applications ]; then
        dest=/Applications
    else
        dest="$HOME/Applications"
        mkdir -p "$dest"
    fi

    fetch Twominal.app.tar.gz
    tar -xzf "$tmp/Twominal.app.tar.gz" -C "$tmp"
    codesign --verify --strict "$tmp/Twominal.app" ||
        fail "Twominal.app's signature does not match its contents."

    rm -rf "$dest/Twominal.app"
    mv "$tmp/Twominal.app" "$dest/Twominal.app"

    version=$(/usr/libexec/PlistBuddy -c 'Print :CFBundleShortVersionString' \
        "$dest/Twominal.app/Contents/Info.plist")
    printf 'Installed Twominal %s in %s.\n' "$version" "$dest"
    if pgrep -x twominal >/dev/null 2>&1; then
        echo "Quit Twominal and open it again to use this version."
    else
        echo "Open it with: open -a Twominal"
    fi
}

install_linux() {
    case "$(uname -m)" in
        x86_64 | amd64) ;;
        *) fail "Twominal's Linux builds are for x86-64, and this computer is $(uname -m)." ;;
    esac
    package=${TWOMINAL_PACKAGE:-}
    if [ -z "$package" ]; then
        if command -v apt-get >/dev/null 2>&1 && command -v dpkg >/dev/null 2>&1; then
            package=deb
        elif command -v dnf >/dev/null 2>&1 || command -v zypper >/dev/null 2>&1; then
            package=rpm
        else
            package=appimage
        fi
    fi

    case "$package" in
        deb)
            fetch Twominal_amd64.deb
            # apt reads the file as its own user.
            chmod 755 "$tmp"
            chmod 644 "$tmp/Twominal_amd64.deb"
            as_root apt-get install -y "$tmp/Twominal_amd64.deb"
            where="with apt"
            ;;
        rpm)
            fetch Twominal_x86_64.rpm
            chmod 755 "$tmp"
            chmod 644 "$tmp/Twominal_x86_64.rpm"
            # The package is not signed: its checksum stood in for that.
            if command -v dnf >/dev/null 2>&1; then
                as_root dnf install -y --nogpgcheck "$tmp/Twominal_x86_64.rpm"
            else
                as_root zypper --non-interactive install --allow-unsigned-rpm "$tmp/Twominal_x86_64.rpm"
            fi
            where="with $(command -v dnf >/dev/null 2>&1 && echo dnf || echo zypper)"
            ;;
        appimage)
            fetch Twominal_amd64.AppImage
            bin="${XDG_BIN_HOME:-$HOME/.local/bin}"
            apps="${XDG_DATA_HOME:-$HOME/.local/share}/applications"
            mkdir -p "$bin" "$apps"
            chmod 755 "$tmp/Twominal_amd64.AppImage"
            mv "$tmp/Twominal_amd64.AppImage" "$bin/twominal"
            printf '%s\n' \
                '[Desktop Entry]' \
                'Type=Application' \
                'Name=Twominal' \
                'Comment=A terminal' \
                "Exec=$bin/twominal" \
                'Icon=utilities-terminal' \
                'Categories=System;TerminalEmulator;' \
                'Terminal=false' > "$apps/twominal.desktop"
            where="in $bin"
            echo "AppImages need FUSE 2: if Twominal does not start, install libfuse2."
            ;;
        *) fail "TWOMINAL_PACKAGE is deb, rpm or appimage, not $package." ;;
    esac

    printf 'Installed Twominal %s.\n' "$where"
    if pgrep -x twominal >/dev/null 2>&1; then
        echo "Quit Twominal and open it again to use this version."
    else
        echo "Open it from your applications, or with: twominal"
    fi
}

main() {
    case "${1:-}" in
        "") url="https://github.com/$repo/releases/latest/download" ;;
        v*) url="https://github.com/$repo/releases/download/$1" ;;
        *) url="https://github.com/$repo/releases/download/v$1" ;;
    esac

    tmp=$(mktemp -d)
    trap 'rm -rf "$tmp"' EXIT

    case "$(uname -s)" in
        Darwin) install_macos ;;
        Linux) install_linux ;;
        *) fail "this script installs on macOS and Linux. On Windows, use install.ps1." ;;
    esac
}

# Called last, so a download cut short runs nothing.
main "$@"
