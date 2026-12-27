# Claude Code loads what this writes before each Bash command. Why, with counts: agent-evals/README.md
[ -n "$CLAUDE_ENV_FILE" ] || exit 0
cat >> "$CLAUDE_ENV_FILE" <<EOF
# zsh stops the whole command when one glob has no match. Pass the glob on, as bash does.
[ -z "\$ZSH_VERSION" ] || setopt no_nomatch
# macOS has no timeout.
command -v timeout >/dev/null || PATH="\$PATH:$CLAUDE_PROJECT_DIR/.claude/bin"
EOF
