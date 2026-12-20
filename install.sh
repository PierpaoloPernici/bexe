#!/bin/sh
set -eu

REPO="PierpaoloPernici/bexe"
VERSION="${BEXE_VERSION:-latest}"
INSTALL_DIR="${BEXE_INSTALL_DIR:-${HOME}/.local/bin}"

if [ "$INSTALL_DIR" != "/" ]; then
  INSTALL_DIR="${INSTALL_DIR%/}"
fi

if [ "$VERSION" = "latest" ]; then
  BASE_URL="https://github.com/${REPO}/releases/latest/download"
else
  case "$VERSION" in
    v*) TAG="$VERSION" ;;
    *) TAG="v${VERSION}" ;;
  esac
  BASE_URL="https://github.com/${REPO}/releases/download/${TAG}"
fi

OS=$(uname -s)
ARCH=$(uname -m)

case "$OS" in
  Linux) OS_PART="linux" ;;
  Darwin) OS_PART="darwin" ;;
  *)
    printf '%s\n' "Error: unsupported operating system '${OS}'. Supported: Linux, Darwin." >&2
    exit 1
    ;;
esac

case "$ARCH" in
  x86_64|amd64) ARCH_PART="x86_64" ;;
  aarch64|arm64) ARCH_PART="aarch64" ;;
  *)
    printf '%s\n' "Error: unsupported architecture '${ARCH}'. Supported: x86_64, amd64, aarch64, arm64." >&2
    exit 1
    ;;
esac

case "${OS_PART}-${ARCH_PART}" in
  linux-x86_64) TARGET="x86_64-unknown-linux-musl" ;;
  linux-aarch64) TARGET="aarch64-unknown-linux-musl" ;;
  darwin-x86_64) TARGET="x86_64-apple-darwin" ;;
  darwin-aarch64) TARGET="aarch64-apple-darwin" ;;
  *)
    printf '%s\n' "Error: unsupported platform '${OS_PART}-${ARCH_PART}'." >&2
    exit 1
    ;;
esac

ARCHIVE_NAME="bexe-${TARGET}.tar.gz"
ARCHIVE_URL="${BASE_URL}/${ARCHIVE_NAME}"
SUMS_URL="${BASE_URL}/SHA256SUMS.txt"

TMP_DIR=$(mktemp -d)
cleanup() {
  rm -rf "$TMP_DIR"
}
trap cleanup EXIT
trap 'cleanup; exit 130' INT
trap 'cleanup; exit 143' TERM

download() {
  _dl_url="$1"
  _dl_dest="$2"
  if command -v curl >/dev/null 2>&1; then
    curl -fsSL -o "$_dl_dest" "$_dl_url"
  elif command -v wget >/dev/null 2>&1; then
    wget -qO "$_dl_dest" "$_dl_url"
  else
    printf '%s\n' "Error: neither 'curl' nor 'wget' is available." >&2
    exit 1
  fi
}

ARCHIVE_PATH="${TMP_DIR}/${ARCHIVE_NAME}"
SUMS_PATH="${TMP_DIR}/SHA256SUMS.txt"

printf '%s\n' "Downloading ${ARCHIVE_NAME} (${VERSION})..."
download "$ARCHIVE_URL" "$ARCHIVE_PATH"
download "$SUMS_URL" "$SUMS_PATH"

if command -v sha256sum >/dev/null 2>&1; then
  ACTUAL_HASH=$(sha256sum "$ARCHIVE_PATH")
  ACTUAL_HASH="${ACTUAL_HASH%%[[:space:]]*}"
elif command -v shasum >/dev/null 2>&1; then
  ACTUAL_HASH=$(shasum -a 256 "$ARCHIVE_PATH")
  ACTUAL_HASH="${ACTUAL_HASH%%[[:space:]]*}"
else
  ACTUAL_HASH=""
fi

if [ -z "$ACTUAL_HASH" ]; then
  printf '%s\n' "Warning: neither 'sha256sum' nor 'shasum' found; skipping checksum verification." >&2
else
  EXPECTED_HASH=""
  while IFS= read -r _line || [ -n "$_line" ]; do
    _line=$(printf '%s' "$_line" | tr -d '\r')
    case "$_line" in
      ""|\#*) continue ;;
    esac
    _hash_field="${_line%%[[:space:]]*}"
    _rest="${_line#"$_hash_field"}"
    _file_field=$(printf '%s' "$_rest" | sed 's/^[[:space:]]*//; s/^\*//; s|^\./||')
    if [ "$_file_field" = "$ARCHIVE_NAME" ]; then
      EXPECTED_HASH="$_hash_field"
      break
    fi
  done < "$SUMS_PATH"

  if [ -z "$EXPECTED_HASH" ]; then
    printf '%s\n' "Error: checksum entry for '${ARCHIVE_NAME}' not found in SHA256SUMS.txt." >&2
    exit 1
  fi

  EXPECTED_HASH=$(printf '%s' "$EXPECTED_HASH" | tr '[:upper:]' '[:lower:]')
  ACTUAL_HASH=$(printf '%s' "$ACTUAL_HASH" | tr '[:upper:]' '[:lower:]')

  if [ "$ACTUAL_HASH" != "$EXPECTED_HASH" ]; then
    printf '%s\n' "Error: SHA256 checksum mismatch for '${ARCHIVE_NAME}'." >&2
    printf '%s\n' "  expected: ${EXPECTED_HASH}" >&2
    printf '%s\n' "  actual:   ${ACTUAL_HASH}" >&2
    exit 1
  fi
fi

EXTRACT_DIR="${TMP_DIR}/extract"
mkdir -p "$EXTRACT_DIR"
tar -xzf "$ARCHIVE_PATH" -C "$EXTRACT_DIR"

BIN_PATH=$(find "$EXTRACT_DIR" -type f -name "bexe" | head -n 1)
if [ -z "$BIN_PATH" ] || [ ! -f "$BIN_PATH" ]; then
  printf '%s\n' "Error: could not find 'bexe' binary in archive '${ARCHIVE_NAME}'." >&2
  exit 1
fi

mkdir -p "$INSTALL_DIR"
if command -v install >/dev/null 2>&1; then
  install -m 755 "$BIN_PATH" "${INSTALL_DIR}/bexe"
else
  cp "$BIN_PATH" "${INSTALL_DIR}/bexe"
  chmod 755 "${INSTALL_DIR}/bexe"
fi

printf '\n%s\n' "Installed bexe to ${INSTALL_DIR}/bexe"
if [ -x "${INSTALL_DIR}/bexe" ]; then
  "${INSTALL_DIR}/bexe" --version || true
fi

case ":${PATH:-}:" in
  *":${INSTALL_DIR}:"*) ;;
  *)
    printf '\n%s\n' "Note: ${INSTALL_DIR} is not in your PATH."
    printf '%s\n' "Add it to your shell configuration:"
    printf '  bash (~/.bashrc):  export PATH="%s:$PATH"\n' "$INSTALL_DIR"
    printf '  zsh  (~/.zshrc):   export PATH="%s:$PATH"\n' "$INSTALL_DIR"
    printf '  fish:              fish_add_path "%s"\n' "$INSTALL_DIR"
    ;;
esac

printf '\n%s\n' "Next steps:"
printf '%s\n' "  bexe init                    Save your Basalt path globally"
printf '%s\n' "  cd /path/to/basalt && bexe   Run inside a Basalt root (zero-config)"
