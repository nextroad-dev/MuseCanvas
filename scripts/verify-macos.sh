#!/usr/bin/env bash
# MuseCanvas macOS release & platform verification checklist (rerunnable, offline-safe).
# Never touches real user DB, real macOS Keychain items automatically, or external APIs.

set -euo pipefail

REPO_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
UNAME_S="$(uname -s 2>/dev/null || echo unknown)"

echo "=== MuseCanvas macOS Verification ==="
echo "Repo: ${REPO_ROOT}"
echo "Host OS: ${UNAME_S}"

if [[ "${UNAME_S}" != "Darwin" ]]; then
  echo ""
  echo "[BLOCKED] macOS native verification cannot run on host '${UNAME_S}'."
  echo "Required macOS host checks (run on macOS 13+ with Xcode CLT, Rust, Bun, Tauri 2):"
  echo "  1. [BLOCKED] Install: .dmg / .app drag-install & Gatekeeper / notarization status"
  echo "  2. [BLOCKED] Upgrade: legacy SQLite v4/v6/v7/v8 DB copy upgrade (2x idempotency)"
  echo "  3. [BLOCKED] Restart: persistence of split ratio, projects, artifacts, 7d capability evidence"
  echo "  4. [BLOCKED] Keyring: macOS Keychain storage (service=MuseCanvas, apple-native feature), zero SQLite secrets"
  echo "  5. [BLOCKED] Scaling: Retina 2x / non-Retina scaling, 960x600 min window, light/dark, reduced motion"
  echo "  6. [BLOCKED] Sandbox: WKWebView HTML/SVG empty sandbox=\"\" + strict CSP blocks scripts & network"
  echo "  7. [BLOCKED] ChinesePath: export/restore backup using path containing CJK characters & spaces"
  echo "  8. [BLOCKED] BackupRestore: restore into isolated test Application Support directory; zero auto-connect"
  echo "  9. [BLOCKED] Uninstall: move .app to Trash and confirm ~/Library/Application Support/net.nextroad.musecanvas retained"
  echo " 10. [BLOCKED] Updater: tauri-plugin-updater offline dependency & production signing/notarization keys absent"
  echo ""
  echo "Exiting 0 with explicit platform blocker status (not a pass)."
  exit 0
fi

# Running on actual macOS host:
INCLUDE_BUILD=0
if [[ "${1:-}" == "--include-app-build" ]]; then
  INCLUDE_BUILD=1
fi

TEMP_DIR="${REPO_ROOT}/src-tauri/target/tmp"
mkdir -p "${TEMP_DIR}"
export TMPDIR="${TEMP_DIR}"

echo "[CHECK] Toolchains"
for tool in bun cargo rustc; do
  if ! command -v "${tool}" >/dev/null 2>&1; then
    echo "[FAIL] Missing required tool: ${tool}"
    exit 1
  fi
  echo "  ${tool}: $("${tool}" --version | head -n 1)"
done

echo "[CHECK] Chinese + space path IO"
CJK_DIR="${TEMP_DIR}/中文路径 测试/MuseCanvas Backup"
trap 'rm -rf "${TEMP_DIR}/中文路径 测试"' EXIT
mkdir -p "${CJK_DIR}"
printf 'MuseCanvas-中文路径验证\n' > "${CJK_DIR}/测试文件.txt"
grep -q 'MuseCanvas-中文路径验证' "${CJK_DIR}/测试文件.txt"
echo "[PASS] ChinesePathIO"

echo "[CHECK] Frontend gates"
(
  cd "${REPO_ROOT}"
  bun run check:tokens
  bun run typecheck
  bun test --isolate
  bun run build
)

echo "[CHECK] Rust offline gates"
(
  cd "${REPO_ROOT}/src-tauri"
  cargo check --offline
  cargo test --offline --test upgrade_backup_rollback
  cargo test --offline --test updater_signature
  cargo test --offline --lib backup
  cargo test --offline --lib capabilities
)

if [[ "${INCLUDE_BUILD}" -eq 1 ]]; then
  echo "[CHECK] Building unsigned local macOS bundle (no upload/notarization)"
  (
    cd "${REPO_ROOT}"
    bun run app:build
  )
else
  echo "[MANUAL] Pass --include-app-build to build local unsigned macOS .app/.dmg bundle"
fi

echo ""
echo "[MANUAL] Complete native WKWebView / Keychain / DMG / notarization gates:"
echo "  - Install .dmg on clean macOS user account"
echo "  - Upgrade isolated copy of legacy DB (v4/v6/v7/v8) and verify zero permission widening"
echo "  - Restart persistence (split ratio, projects, artifacts, 7d capability evidence)"
echo "  - macOS Keychain (service=MuseCanvas): verify API keys/tokens live in Keychain only"
echo "  - Retina 2x & 960x600 window, light/dark, keyboard nav, prefers-reduced-motion"
echo "  - WKWebView HTML/SVG empty sandbox=\"\" + strict CSP blocks scripts & network"
echo "  - Backup export/restore under Chinese path + clean profile + zero auto-connect"
echo "  - Uninstall (.app to Trash) retains ~/Library/Application Support/net.nextroad.musecanvas"
echo "[BLOCKED] Production signing, notarization, and tauri-plugin-updater live rollout require release secrets & plugin fetch."
