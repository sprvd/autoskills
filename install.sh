#!/usr/bin/env sh
set -eu

REPO="${AUTOSKILLS_REPO:-sprvd/autoskills}"
VERSION="${AUTOSKILLS_VERSION:-latest}"
INSTALL_DIR="${AUTOSKILLS_INSTALL_DIR:-$HOME/.local/bin}"

say() {
    printf '%s\n' "$*"
}

err() {
    printf 'error: %s\n' "$*" >&2
    exit 1
}

need_cmd() {
    command -v "$1" >/dev/null 2>&1 || err "required command '$1' not found"
}

detect_target() {
    os="$(uname -s)"
    arch="$(uname -m)"

    case "$os" in
        Darwin) os_part="apple-darwin" ;;
        Linux) os_part="unknown-linux-gnu" ;;
        *) err "unsupported operating system: $os (build from source with 'cargo install --git https://github.com/$REPO')" ;;
    esac

    case "$arch" in
        arm64|aarch64) arch_part="aarch64" ;;
        x86_64|amd64) arch_part="x86_64" ;;
        *) err "unsupported architecture: $arch (build from source with 'cargo install --git https://github.com/$REPO')" ;;
    esac

    printf '%s-%s' "$arch_part" "$os_part"
}

sha256_file() {
    if command -v sha256sum >/dev/null 2>&1; then
        sha256sum "$1" | awk '{print $1}'
    elif command -v shasum >/dev/null 2>&1; then
        shasum -a 256 "$1" | awk '{print $1}'
    else
        return 1
    fi
}

main() {
    need_cmd curl
    need_cmd tar
    need_cmd mktemp

    target="$(detect_target)"
    archive="autoskills-${target}.tar.gz"

    if [ "$VERSION" = "latest" ]; then
        base_url="https://github.com/${REPO}/releases/latest/download"
    else
        base_url="https://github.com/${REPO}/releases/download/${VERSION}"
    fi

    tmp_dir="$(mktemp -d)"
    trap 'rm -rf "$tmp_dir"' EXIT INT TERM

    say "Downloading autoskills (${VERSION}, ${target})..."
    curl -fsSL "${base_url}/${archive}" -o "${tmp_dir}/${archive}" \
        || err "failed to download ${base_url}/${archive}. Make sure a release has been published or install from source via cargo."

    if curl -fsSL "${base_url}/checksums.txt" -o "${tmp_dir}/checksums.txt" 2>/dev/null; then
        expected="$(awk -v file="$archive" '$2 == file || $2 == ("*" file) { print $1 }' "${tmp_dir}/checksums.txt")"
        if [ -n "$expected" ]; then
            if actual="$(sha256_file "${tmp_dir}/${archive}")"; then
                if [ "$expected" != "$actual" ]; then
                    err "checksum mismatch for ${archive} (expected ${expected}, got ${actual})"
                fi
                say "Verified SHA-256 checksum."
            fi
        fi
    fi

    tar -xzf "${tmp_dir}/${archive}" -C "${tmp_dir}"
    [ -f "${tmp_dir}/autoskills" ] || err "binary 'autoskills' not found in archive"

    mkdir -p "$INSTALL_DIR"
    cp "${tmp_dir}/autoskills" "${INSTALL_DIR}/autoskills.tmp"
    chmod 755 "${INSTALL_DIR}/autoskills.tmp"
    mv "${INSTALL_DIR}/autoskills.tmp" "${INSTALL_DIR}/autoskills"

    say "Installed autoskills to ${INSTALL_DIR}/autoskills"

    case ":${PATH}:" in
        *":${INSTALL_DIR}:"*) ;;
        *)
            say ""
            say "Note: ${INSTALL_DIR} is not in your PATH. Add it with:"
            say "  export PATH=\"${INSTALL_DIR}:\$PATH\""
            ;;
    esac

    say ""
    say "Next steps:"
    say "  autoskills init"
    say "  autoskills scan --dry-run"
}

main "$@"
