#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd -P)"
APP_NAME="Phasepatch"
EXECUTABLE_NAME="rkbx_link"
BUNDLE_ID="com.adityarathod.phasepatch"
APP_DIR="${ROOT_DIR}/${APP_NAME}.app"
# Keep the bundle identifier and app-data identity independent of the display name.
ICON_SRC="${ROOT_DIR}/assets/AppIcon.png"
SKIP_BUILD=0
NO_SIGN=0
MAKE_ZIP=0

for arg in "$@"; do
  case "$arg" in
    --skip-build) SKIP_BUILD=1 ;;
    --no-sign) NO_SIGN=1 ;;
    --zip) MAKE_ZIP=1 ;;
    *)
      echo "Unknown argument: $arg" >&2
      exit 1
      ;;
  esac
done

if [[ "${MAKE_ZIP}" -eq 1 && "${NO_SIGN}" -eq 1 ]]; then
  echo "Error: distribution ZIPs require signing." >&2
  exit 1
fi

VERSION="$(grep -E '^version\s*=' "${ROOT_DIR}/Cargo.toml" | head -n 1 | sed -E 's/.*"([^"]+)".*/\1/')"
if [[ -z "${VERSION}" ]]; then
  VERSION="1.2.0"
fi

ZIP_PATH="${ROOT_DIR}/${APP_NAME}-${VERSION}-macos-arm64.zip"

# Keep developer usernames and absolute source locations out of panic/trace
# strings and debug metadata. Use Cargo's encoded flags so paths with spaces
# remain single rustc arguments. Keep any flags the operator already supplied.
BUILD_FLAGS="${CARGO_ENCODED_RUSTFLAGS-}"
append_build_flag() {
  if [[ -n "${BUILD_FLAGS}" ]]; then
    BUILD_FLAGS+=$'\x1f'
  fi
  BUILD_FLAGS+="$1"
}
if [[ -z "${CARGO_ENCODED_RUSTFLAGS+x}" && -n "${RUSTFLAGS:-}" ]]; then
  read -r -a EXISTING_RUSTFLAGS <<< "${RUSTFLAGS}"
  for flag in "${EXISTING_RUSTFLAGS[@]}"; do
    append_build_flag "${flag}"
  done
fi

PRIVATE_PREFIXES=("${HOME}" "${ROOT_DIR}" "${CARGO_HOME:-${HOME}/.cargo}" "${RUSTUP_HOME:-${HOME}/.rustup}")
append_build_flag "--remap-path-prefix=${HOME}=/build-home"
append_build_flag "--remap-path-prefix=${CARGO_HOME:-${HOME}/.cargo}=/cargo"
append_build_flag "--remap-path-prefix=${RUSTUP_HOME:-${HOME}/.rustup}=/rustup"
append_build_flag "--remap-path-prefix=${ROOT_DIR}=/source"

if [[ "${SKIP_BUILD}" -eq 0 ]]; then
  echo "==> Building ${APP_NAME} v${VERSION} (release, remapped source paths)..."
  CARGO_ENCODED_RUSTFLAGS="${BUILD_FLAGS}" cargo build --release --locked --manifest-path "${ROOT_DIR}/Cargo.toml"
fi

# Check raw bytes (including non-ASCII filenames); no private path is printed.
# A C/C++ dependency or env! literal can evade rustc path remapping, so do not
# distribute a binary which still contains an actual build-machine path.
check_private_paths() {
  local file="$1" prefix status
  for prefix in "${PRIVATE_PREFIXES[@]}"; do
    [[ -n "${prefix}" && "${prefix}" != "/" ]] || continue
    if LC_ALL=C grep -aFq -- "${prefix}" "${file}"; then
      echo "Error: private build path present in $(basename "${file}"); rebuild the release with path remapping." >&2
      return 1
    else
      status=$?
      if [[ "${status}" -ne 1 ]]; then
        echo "Error: could not inspect $(basename "${file}") for build paths." >&2
        return 1
      fi
    fi
  done
}

BIN_PATH="${ROOT_DIR}/target/release/${EXECUTABLE_NAME}"
if [[ ! -x "${BIN_PATH}" ]]; then
  echo "Error: release binary not found at ${BIN_PATH}" >&2
  exit 1
fi

if [[ "${MAKE_ZIP}" -eq 1 ]]; then
  check_private_paths "${BIN_PATH}"
  if [[ "$(lipo -archs "${BIN_PATH}")" != "arm64" ]]; then
    echo "Error: distribution ZIP must contain an arm64 executable." >&2
    exit 1
  fi
fi

if [[ ! -f "${ICON_SRC}" ]]; then
  echo "Error: icon source PNG not found at ${ICON_SRC}" >&2
  exit 1
fi

TMP_DIR="$(mktemp -d "${ROOT_DIR}/.phasepatch-build.XXXXXX")"
PREVIOUS_APP="${TMP_DIR}/previous.app"
REPLACED=0
cleanup() {
  if [[ -e "${PREVIOUS_APP}" && "${REPLACED}" -eq 0 ]]; then
    if [[ -e "${APP_DIR}" ]]; then
      mv "${APP_DIR}" "${TMP_DIR}/failed.app" || {
        echo "Previous bundle retained at ${PREVIOUS_APP}" >&2
        return
      }
    fi
    mv "${PREVIOUS_APP}" "${APP_DIR}" || {
      echo "Previous bundle retained at ${PREVIOUS_APP}" >&2
      return
    }
  fi
  rm -rf "${TMP_DIR}"
}
trap cleanup EXIT
STAGED_APP="${TMP_DIR}/${APP_NAME}.app"

ICONSET_DIR="${TMP_DIR}/AppIcon.iconset"
ICNS_OUT="${TMP_DIR}/AppIcon.icns"
mkdir -p "${ICONSET_DIR}"

echo "==> Generating AppIcon.icns from ${ICON_SRC}..."
# Normalize source to PNG RGBA square first so sips resizing is always clean
BASE_PNG="${TMP_DIR}/base_1024.png"
sips -s format png -z 1024 1024 "${ICON_SRC}" --out "${BASE_PNG}" >/dev/null

declare -a SIZES=(
  "16 icon_16x16.png"
  "32 icon_16x16@2x.png"
  "32 icon_32x32.png"
  "64 icon_32x32@2x.png"
  "128 icon_128x128.png"
  "256 icon_128x128@2x.png"
  "256 icon_256x256.png"
  "512 icon_256x256@2x.png"
  "512 icon_512x512.png"
  "1024 icon_512x512@2x.png"
)

for entry in "${SIZES[@]}"; do
  size="${entry%% *}"
  name="${entry#* }"
  sips -z "${size}" "${size}" "${BASE_PNG}" --out "${ICONSET_DIR}/${name}" >/dev/null
done

iconutil -c icns "${ICONSET_DIR}" -o "${ICNS_OUT}"

echo "==> Assembling staged ${APP_NAME}.app..."
mkdir -p "${STAGED_APP}/Contents/MacOS" "${STAGED_APP}/Contents/Resources"

cp "${BIN_PATH}" "${STAGED_APP}/Contents/MacOS/${EXECUTABLE_NAME}"
chmod +x "${STAGED_APP}/Contents/MacOS/${EXECUTABLE_NAME}"

cp "${ICNS_OUT}" "${STAGED_APP}/Contents/Resources/AppIcon.icns"
cp "${ROOT_DIR}/assets/default-config" "${STAGED_APP}/Contents/Resources/config"
cp "${ROOT_DIR}/LICENSE" "${ROOT_DIR}/README.md" "${ROOT_DIR}/MACOS_SETUP.md" "${ROOT_DIR}/resign_rekordbox.sh" "${STAGED_APP}/Contents/Resources/"

printf 'APPL????' > "${STAGED_APP}/Contents/PkgInfo"

cat > "${STAGED_APP}/Contents/Info.plist" <<EOF
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>CFBundleDevelopmentRegion</key>
  <string>en</string>
  <key>CFBundleDisplayName</key>
  <string>${APP_NAME}</string>
  <key>CFBundleExecutable</key>
  <string>${EXECUTABLE_NAME}</string>
  <key>CFBundleIconFile</key>
  <string>AppIcon</string>
  <key>CFBundleIdentifier</key>
  <string>${BUNDLE_ID}</string>
  <key>CFBundleInfoDictionaryVersion</key>
  <string>6.0</string>
  <key>CFBundleName</key>
  <string>${APP_NAME}</string>
  <key>CFBundlePackageType</key>
  <string>APPL</string>
  <key>CFBundleShortVersionString</key>
  <string>${VERSION}</string>
  <key>CFBundleVersion</key>
  <string>${VERSION}</string>
  <key>LSApplicationCategoryType</key>
  <string>public.app-category.music</string>
  <key>LSMinimumSystemVersion</key>
  <string>13.0</string>
  <key>NSHighResolutionCapable</key>
  <true/>
  <key>NSSupportsAutomaticGraphicsSwitching</key>
  <true/>
  <key>NSLocalNetworkUsageDescription</key>
  <string>Phasepatch uses the local network to sync tempo and beat phase over Ableton Link, OSC, and sACN.</string>
</dict>
</plist>
EOF

# Validate the staged layout before replacing any existing installation.
plutil -lint "${STAGED_APP}/Contents/Info.plist"
test -x "${STAGED_APP}/Contents/MacOS/${EXECUTABLE_NAME}"
test -s "${STAGED_APP}/Contents/Resources/config"
xattr -cr "${STAGED_APP}" 2>/dev/null || true

if [[ "${NO_SIGN}" -eq 0 ]]; then
  IDENTITY="${SIGN_IDENTITY:--}"
  echo "==> Signing staged bundle with identity: ${IDENTITY}"
  codesign --force --deep --sign "${IDENTITY}" "${STAGED_APP}"
  codesign --verify --deep --strict --verbose=2 "${STAGED_APP}"
fi

if [[ "${MAKE_ZIP}" -eq 1 ]]; then
  echo "==> Verifying sanitized distribution resources..."
  while IFS= read -r -d '' resource; do
    check_private_paths "${resource}"
  done < <(find "${STAGED_APP}" -type f -print0)

  echo "==> Creating signed app ZIP..."
  STAGED_ZIP="${TMP_DIR}/release.zip"
  VERIFY_DIR="${TMP_DIR}/extracted"
  mkdir -p "${VERIFY_DIR}"
  # ditto preserves macOS bundles and executable permissions. Exclude Finder
  # metadata and resource forks, which the app does not need.
  ditto -c -k --keepParent --norsrc --noextattr --noqtn "${STAGED_APP}" "${STAGED_ZIP}"
  ditto -x -k --norsrc "${STAGED_ZIP}" "${VERIFY_DIR}"
  VERIFY_APP="${VERIFY_DIR}/${APP_NAME}.app"
  test -x "${VERIFY_APP}/Contents/MacOS/${EXECUTABLE_NAME}"
  cmp "${STAGED_APP}/Contents/MacOS/${EXECUTABLE_NAME}" "${VERIFY_APP}/Contents/MacOS/${EXECUTABLE_NAME}"
  cmp "${STAGED_APP}/Contents/Resources/config" "${VERIFY_APP}/Contents/Resources/config"
  plutil -lint "${VERIFY_APP}/Contents/Info.plist"
  codesign --verify --deep --strict --verbose=2 "${VERIFY_APP}"
fi

# The EXIT trap restores the previous app if any installation step fails.
if [[ -e "${APP_DIR}" ]]; then
  mv "${APP_DIR}" "${PREVIOUS_APP}"
fi
mv "${STAGED_APP}" "${APP_DIR}"
if [[ "${NO_SIGN}" -eq 0 ]]; then
  codesign --verify --deep --strict --verbose=2 "${APP_DIR}"
fi
if [[ "${MAKE_ZIP}" -eq 1 ]]; then
  mv -f "${STAGED_ZIP}" "${ZIP_PATH}"
fi
REPLACED=1
echo "==> Built ${APP_DIR}"
if [[ "${MAKE_ZIP}" -eq 1 ]]; then
  echo "==> Built verified signed ZIP: ${ZIP_PATH}"
  shasum -a 256 "${ZIP_PATH}"
fi
