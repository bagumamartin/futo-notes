#!/usr/bin/env bash
# Install the versioned user units and enable the local-time nightly timer.
set -euo pipefail

repo_root="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
config_dir="$HOME/.config/futo-notes-qa"
unit_dir="$HOME/.config/systemd/user"
env_file="$config_dir/nightly.env"
gitlab_env_file="$config_dir/gitlab.env"

mkdir -p "$config_dir" "$unit_dir"
if [[ ! -f "$env_file" ]]; then
  printf 'FUTO_NOTES_QA_REPO=%s\n' "$repo_root" >"$env_file"
fi
if [[ ! -f "$gitlab_env_file" ]]; then
  # Start with no startup files, then source zshrc with its output suppressed.
  # Some profiles print banners or configure ZLE, which must not become part of
  # the token written for the non-interactive systemd service.
  gitlab_token="$(zsh -dfc 'exec 3>&1; exec >/dev/null 2>&1; source "$HOME/.zshrc"; print -rn -- "$GITLAB_TOKEN" >&3')"
  if [[ -n "$gitlab_token" ]]; then
    (umask 077; printf 'GITLAB_TOKEN=%s\n' "$gitlab_token" >"$gitlab_env_file")
  else
    echo "GitLab token not found in zsh; issues remain disabled until $gitlab_env_file is created." >&2
  fi
fi

install -m 0644 "$repo_root/qa/nightly/systemd/futo-notes-nightly.service" "$unit_dir/futo-notes-nightly.service"
install -m 0644 "$repo_root/qa/nightly/systemd/futo-notes-nightly.timer" "$unit_dir/futo-notes-nightly.timer"
systemctl --user daemon-reload
systemctl --user enable --now futo-notes-nightly.timer
systemctl --user list-timers futo-notes-nightly.timer --no-pager
