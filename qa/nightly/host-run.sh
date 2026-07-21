#!/usr/bin/env bash
# Non-interactive host environment for the bounded nightly runner.
set -euo pipefail

qa_home="${HOME:?HOME must be set}"
repo_root="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
node_bin="${FUTO_NOTES_QA_NODE:-$qa_home/.nvm/versions/node/v22.22.0/bin/node}"

export PATH="$qa_home/.nvm/versions/node/v22.22.0/bin:$qa_home/.bun/bin:$qa_home/.cargo/bin:$qa_home/Android/Sdk/platform-tools:/usr/local/bin:/usr/bin:/bin"
export ANDROID_HOME="${ANDROID_HOME:-$qa_home/Android/Sdk}"
export ANDROID_NDK_HOME="${ANDROID_NDK_HOME:-$ANDROID_HOME/ndk/28.2.13676358}"
export JAVA_HOME="${FUTO_NOTES_QA_JAVA_HOME:-$qa_home/.gradle/jdks/eclipse_adoptium-17-amd64-linux.2}"
export FUTO_NOTES_QA_HEADLESS=1

[[ -x "$node_bin" ]] || { echo "nightly QA Node runtime not found: $node_bin" >&2; exit 1; }
[[ -x "$JAVA_HOME/bin/java" ]] || { echo "nightly QA JDK 17 not found: $JAVA_HOME" >&2; exit 1; }
exec "$node_bin" "$repo_root/qa/nightly/run.mjs" "$@"
