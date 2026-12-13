#!/usr/bin/env bash
# Fetches and verifies the prebuilt self-contained static libghostty-vt archive.
# No Zig toolchain is required for normal builds or CI.
set -euo pipefail

VERSION="1.1.0"
TAG="vendor-libghostty-vt-${VERSION}"
ARCHIVE="libghostty-vt-${VERSION}-linux-x86_64.tar.gz"
EXPECTED_SHA256="b8d97e80e0afc841956acf63df5714583e6b236e38d05cb55e72c8a11736367f"
URL="https://github.com/xifan2333/ftty/releases/download/${TAG}/${ARCHIVE}"

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd "${SCRIPT_DIR}/.." && pwd)"
DEST="${1:-${REPO_ROOT}/target/vendor/libghostty-vt}"
STAMP="${DEST}/.sha256"

if [ -f "${DEST}/lib/libghostty-vt.a" ] && [ -f "${STAMP}" ] && [ "$(cat "${STAMP}")" = "${EXPECTED_SHA256}" ]; then
  echo "libghostty-vt ${VERSION} already cached in ${DEST}"
  exit 0
fi

TMP_DIR="$(mktemp -d)"
trap 'rm -rf "${TMP_DIR}"' EXIT

echo "Fetching prebuilt libghostty-vt ${VERSION} from ${URL}..."
curl -fsSL --retry 5 --retry-delay 2 --retry-all-errors "${URL}" -o "${TMP_DIR}/${ARCHIVE}"
echo "${EXPECTED_SHA256}  ${TMP_DIR}/${ARCHIVE}" | sha256sum -c -

rm -rf "${DEST}"
mkdir -p "${DEST}"
tar -xzf "${TMP_DIR}/${ARCHIVE}" -C "${DEST}"
printf '%s\n' "${EXPECTED_SHA256}" > "${STAMP}"
echo "Installed libghostty-vt ${VERSION} into ${DEST}"
