#!/usr/bin/env bash
set -euo pipefail

usage() {
  cat <<'EOF' >&2
usage: scripts/prepare_bundled_exiftool.sh <os-name> [exiftool-version]

examples:
  scripts/prepare_bundled_exiftool.sh macos-latest 13.70
  scripts/prepare_bundled_exiftool.sh windows-latest
EOF
}

normalize_os_name() {
  local os_name="$1"
  case "$os_name" in
    macos | macos-latest)
      echo "macos"
      ;;
    windows | windows-latest)
      echo "windows"
      ;;
    *)
      echo "unsupported os name: ${os_name}" >&2
      exit 2
      ;;
  esac
}

resolve_exiftool_version() {
  local explicit_version="${1:-}"
  if [[ -n "$explicit_version" ]]; then
    echo "$explicit_version"
    return
  fi

  if [[ -n "${EXIFTOOL_VERSION:-}" ]]; then
    echo "$EXIFTOOL_VERSION"
    return
  fi

  echo "13.70"
}

clean_bundle_dir() {
  local bundle_dir="$1"
  mkdir -p "$bundle_dir"
  shopt -s dotglob nullglob
  local entry
  for entry in "$bundle_dir"/*; do
    if [[ "$(basename "$entry")" == "README.md" ]]; then
      continue
    fi
    chmod -R u+w "$entry" 2>/dev/null || true
    rm -rf "$entry"
  done
  shopt -u dotglob nullglob
}

cleanup_temp_dir() {
  local dir_path="$1"
  if [[ ! -d "$dir_path" ]]; then
    return
  fi
  chmod -R u+w "$dir_path" 2>/dev/null || true
  rm -rf "$dir_path" 2>/dev/null || true
}

first_match_path() {
  local search_root="$1"
  shift
  find "$search_root" "$@" -print -quit
}

extract_zip_archive() {
  local archive_path="$1"
  local dest_dir="$2"

  if command -v unzip >/dev/null 2>&1; then
    unzip -q "$archive_path" -d "$dest_dir"
    return
  fi

  if command -v bsdtar >/dev/null 2>&1; then
    bsdtar -xf "$archive_path" -C "$dest_dir"
    return
  fi

  # Git Bash can resolve tar to GNU tar, which cannot extract ZIP files.
  if [[ "${OS:-}" == "Windows_NT" ]]; then
    local windows_tar
    windows_tar="$(cygpath -S)/tar.exe"
    "$windows_tar" -xf "$archive_path" -C "$dest_dir"
    return
  fi

  tar -xf "$archive_path" -C "$dest_dir"
}

# ExifTool's official SourceForge download pages publish these SHA-256 values.
# https://sourceforge.net/projects/exiftool/files/Image-ExifTool-13.70.tar.gz/download
# https://sourceforge.net/projects/exiftool/files/exiftool-13.70_64.zip/download
# When updating the version, independently verify and update both hashes.
expected_archive_sha256() {
  case "$1/$2" in
    macos/13.70)
      echo "ccbdf91d0d1ce9e2178f543eade27fc68353b9ee9f69f153d97506a4705484b9"
      ;;
    windows/13.70)
      echo "e57d6ad01bbfe958f42fecdf9d5ff9aaa8ab6307910fc7a9fef0a34454fabd77"
      ;;
    *)
      echo "no reviewed SHA-256 for ExifTool $2 on $1" >&2
      return 1
      ;;
  esac
}

verify_archive_sha256() {
  local archive_path="$1"
  local expected="$2"
  local digest_output
  if command -v sha256sum >/dev/null 2>&1; then
    digest_output="$(sha256sum "$archive_path")" || return 1
  elif command -v shasum >/dev/null 2>&1; then
    digest_output="$(shasum -a 256 "$archive_path")" || return 1
  else
    echo "SHA-256 verification tool not available" >&2
    return 1
  fi
  if [[ "${digest_output%% *}" != "$expected" ]]; then
    echo "SHA-256 verification failed for ExifTool archive" >&2
    return 1
  fi
}

download_with_fallback() {
  local output_path="$1"
  local expected="$2"
  shift 2

  local url=""
  for url in "$@"; do
    echo "Attempting download: ${url}"
    if curl --proto '=https' --proto-redir '=https' --tlsv1.2 -fsSL "$url" -o "$output_path"; then
      if verify_archive_sha256 "$output_path" "$expected"; then
        echo "ExifTool archive SHA-256 verified"
        return 0
      fi
    fi
  done

  echo "failed to download archive from all candidate URLs" >&2
  return 1
}

prepare_unix_bundle() {
  local os_name="$1"
  local version="$2"
  local repo_root="$3"
  local expected="$4"
  local destination_dir="$repo_root/crates/gui/src-tauri/resources/bin/${os_name}"
  local work_dir
  work_dir="$(mktemp -d)"
  local archive_path="$work_dir/exiftool.tar.gz"

  if ! download_with_fallback \
    "$archive_path" "$expected" \
    "https://downloads.sourceforge.net/project/exiftool/Image-ExifTool-${version}.tar.gz" \
    "https://sourceforge.net/projects/exiftool/files/Image-ExifTool-${version}.tar.gz/download"; then
    cleanup_temp_dir "$work_dir"
    exit 1
  fi

  tar -xzf "$archive_path" -C "$work_dir"

  local extracted_dir
  extracted_dir="$(
    first_match_path "$work_dir" -mindepth 1 -maxdepth 1 -type d -name 'Image-ExifTool-*'
  )"
  if [[ -z "$extracted_dir" ]]; then
    echo "failed to locate extracted ExifTool directory for ${os_name}" >&2
    cleanup_temp_dir "$work_dir"
    exit 1
  fi

  if [[ ! -f "$extracted_dir/exiftool" ]]; then
    echo "missing exiftool executable in archive for ${os_name}" >&2
    cleanup_temp_dir "$work_dir"
    exit 1
  fi

  if [[ ! -d "$extracted_dir/lib" ]]; then
    echo "missing lib directory in archive for ${os_name}" >&2
    cleanup_temp_dir "$work_dir"
    exit 1
  fi

  clean_bundle_dir "$destination_dir"
  cp "$extracted_dir/exiftool" "$destination_dir/exiftool"
  cp -R "$extracted_dir/lib" "$destination_dir/lib"
  chmod +x "$destination_dir/exiftool"
  cleanup_temp_dir "$work_dir"
}

prepare_windows_bundle() {
  local version="$1"
  local repo_root="$2"
  local expected="$3"
  local destination_dir="$repo_root/crates/gui/src-tauri/resources/bin/windows"
  local work_dir
  work_dir="$(mktemp -d)"
  local archive_path="$work_dir/exiftool.zip"

  if ! download_with_fallback \
    "$archive_path" "$expected" \
    "https://downloads.sourceforge.net/project/exiftool/exiftool-${version}_64.zip" \
    "https://sourceforge.net/projects/exiftool/files/exiftool-${version}_64.zip/download"; then
    cleanup_temp_dir "$work_dir"
    exit 1
  fi

  extract_zip_archive "$archive_path" "$work_dir"

  local source_file
  source_file="$(
    first_match_path "$work_dir" -type f \( -name 'exiftool(-k).exe' -o -name 'exiftool.exe' \)
  )"
  if [[ -z "$source_file" ]]; then
    echo "failed to locate Windows ExifTool executable in archive" >&2
    cleanup_temp_dir "$work_dir"
    exit 1
  fi

  local runtime_dir
  runtime_dir="$(first_match_path "$work_dir" -type d -name 'exiftool_files')"
  if [[ -z "$runtime_dir" ]]; then
    echo "failed to locate Windows ExifTool runtime directory in archive" >&2
    cleanup_temp_dir "$work_dir"
    exit 1
  fi

  clean_bundle_dir "$destination_dir"
  cp "$source_file" "$destination_dir/exiftool.exe"
  cp -R "$runtime_dir" "$destination_dir/exiftool_files"
  cleanup_temp_dir "$work_dir"
}

main() {
  if [[ $# -lt 1 ]]; then
    usage
    exit 2
  fi

  target_os="$(normalize_os_name "$1")"
  exiftool_version="$(resolve_exiftool_version "${2:-}")"
  expected_sha256="$(expected_archive_sha256 "$target_os" "$exiftool_version")"
  repo_root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"

  echo "Preparing bundled ExifTool ${exiftool_version} for ${target_os}..."

  case "$target_os" in
    macos)
      prepare_unix_bundle "$target_os" "$exiftool_version" "$repo_root" "$expected_sha256"
      ;;
    windows)
      prepare_windows_bundle "$exiftool_version" "$repo_root" "$expected_sha256"
      ;;
  esac

  echo "Bundled ExifTool prepared for ${target_os}."
}

if [[ "${BASH_SOURCE[0]}" == "$0" ]]; then
  main "$@"
fi
