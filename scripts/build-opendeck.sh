#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
TARGET_TRIPLE="${TARGET_TRIPLE:-x86_64-unknown-linux-gnu}"
PLUGIN_DIR_NAME="dev.gustavof.oasteam.sdPlugin"
DIST_DIR="${ROOT_DIR}/dist/${PLUGIN_DIR_NAME}"

cd "${ROOT_DIR}"

cargo build --release --target "${TARGET_TRIPLE}"

rm -rf "${DIST_DIR}"
mkdir -p "${DIST_DIR}"
cp -r assets/* "${DIST_DIR}/"
cp -r pi "${DIST_DIR}/pi"

case "${TARGET_TRIPLE}" in
  x86_64-unknown-linux-gnu)
    cp "target/${TARGET_TRIPLE}/release/oasteam" "${DIST_DIR}/oasteam-x86_64-unknown-linux-gnu"
    ;;
  aarch64-unknown-linux-gnu)
    cp "target/${TARGET_TRIPLE}/release/oasteam" "${DIST_DIR}/oasteam-aarch64-unknown-linux-gnu"
    ;;
  *)
    echo "Unsupported TARGET_TRIPLE: ${TARGET_TRIPLE}" >&2
    exit 1
    ;;
esac

echo "OpenDeck plugin staged at: ${DIST_DIR}"
