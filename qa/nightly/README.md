# Nightly QA pilot

`qa/nightly/run.mjs` is the bounded, repository-owned nightly QA entry point.
It selects named deterministic missions from the most recent client and server
commits, saves their synthetic evidence, then
asks a small independent OpenRouter panel to judge that evidence. Models cannot
run commands, select a test, access a vault, or create issues.

## Host secret

Store the OpenRouter key outside the repository:

```text
~/.config/futo-notes-qa/openrouter.env
```

with mode `0600` and this sole field:

```text
OPENROUTER_API_KEY=...
```

To file issues, also create `~/.config/futo-notes-qa/gitlab.env` with mode
`0600` and a GitLab project or personal access token that has `api` scope:

```text
GITLAB_TOKEN=...
```

The runner first searches all project issues for its stable finding marker. It
then creates at most one issue per finding, using a title that starts with
`[automated QA]`. A missing or invalid token is recorded in the run artifact;
it does not hide a test failure or cause duplicate issues.

To replay filing from a completed run after configuring the token:

```bash
node qa/nightly/file-findings.mjs --summary ~/.local/state/futo-notes-nightly/runs/<timestamp>/summary.json
```

## One-off pilot

On the QA host, `jfedora`:

```bash
qa/nightly/host-run.sh --baseline --budget-usd 10
```

The runner claims an isolated Android emulator, resets only the debug package,
and uses the accessibility tree to locate native controls. Depending on the
changed paths, it runs Android JVM units, browser P0 regressions, the non-flaky
desktop↔desktop E2EE safety matrix against fresh local `futo-notes-server`
instances, and the Rust workspace. Artifacts live under:

```text
~/.local/state/futo-notes-nightly/runs/<timestamp>/
```

The current model panel reserves $6.75 of the $10 cap:

- GLM 5.2 — primary finding
- Qwen 3.7 Plus — low-cost independent check; OpenRouter had no Qwen 3.8 ID
- Kimi K3 — independent high-reasoning review
- Gemma 4 26B — low-cost tiebreaker

Each response records OpenRouter's reported exact cost. The runner refuses to
start a panel whose declared reservations exceed the run budget.

The panel routes first through its named US/EU-preferred provider order
(`nebius`, `together`, `fireworks`, `deepinfra`, `cerebras`). Qwen 3.7 Plus
and Kimi K3 may then use only their explicit Alibaba and Moonshot AI endpoint,
respectively—never an unknown automatic fallback. Each result records the
actual provider. This is a provider-location preference, not an EU-residency
guarantee; OpenRouter documents guaranteed EU in-region routing as an
Enterprise capability.

## Nightly scheduling

The enabled production pilot runs on `jfedora` as the `justin` user. Its
versioned systemd user timer invokes the same bounded runner as the one-off
command, so a manual run and a scheduled run exercise the same code path.

Install or refresh the timer on `jfedora` after changing these files:

```bash
ssh justin@jfedora 'cd ~/Developer/futo-notes && qa/nightly/install-systemd-user.sh'
```

It runs once nightly at 02:37 local time with up to 20 minutes of jitter and
persists missed runs. Android boots its claimed QA-only AVD headlessly. When
neither repository has a relevant new commit, it skips model calls entirely.
The desktop leg still needs a durable graphical surface; when none exists, it
is recorded as **blocked**, rather than misreported as a product failure. A
dedicated Xvfb/Weston service is the next host-hardening step for unattended
desktop coverage.

Verify that the timer remains installed and see its next scheduled run:

```bash
ssh justin@jfedora 'systemctl --user is-enabled futo-notes-nightly.timer && systemctl --user is-active futo-notes-nightly.timer && systemctl --user list-timers futo-notes-nightly.timer --no-pager'
```

The timer runs with the repository path recorded in
`~/.config/futo-notes-qa/nightly.env`; secrets remain outside the repository in
the files described above. `Persistent=true` means a missed scheduled time is
picked up when the `jfedora` user service manager next becomes available.
