#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
PLUGIN_DIR_NAME="dev.gustavof.oasteam.sdPlugin"
CONFIG_HOME="${XDG_CONFIG_HOME:-$HOME/.config}"
OPENDECK_PLUGINS_DIR="${OPENDECK_PLUGINS_DIR:-${CONFIG_HOME}/opendeck/plugins}"
TARGET_PLUGIN_DIR="${OPENDECK_PLUGINS_DIR}/${PLUGIN_DIR_NAME}"
STAGED_PLUGIN_DIR="${ROOT_DIR}/dist/${PLUGIN_DIR_NAME}"

"${ROOT_DIR}/scripts/build-opendeck.sh"

mkdir -p "${OPENDECK_PLUGINS_DIR}"
rm -rf "${TARGET_PLUGIN_DIR}"
cp -r "${STAGED_PLUGIN_DIR}" "${TARGET_PLUGIN_DIR}"

echo "OpenDeck plugin deployed to: ${TARGET_PLUGIN_DIR}"
