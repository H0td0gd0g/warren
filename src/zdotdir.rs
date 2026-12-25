//! Generation of the dedicated `ZDOTDIR` that child shells use. The user's own
//! `~/.zshrc` is never modified: the generated rc sources it normally, then
//! layers warren's live-reload hook and the `find-command` widget on top.

use crate::config;
use crate::paths;
use anyhow::Result;

/// `.zshenv` for the child: load the user's real one (if any) first.
const ZSHENV: &str = r#"# warren child .zshenv -- generated, do not edit.
# Load the user's real .zshenv first, if they have one.
if [[ -n ${WARREN_REAL_ZDOTDIR:-} && -f $WARREN_REAL_ZDOTDIR/.zshenv ]]; then
  source $WARREN_REAL_ZDOTDIR/.zshenv
fi
"#;

/// `.zshrc` for the child.
const ZSHRC: &str = r#"# warren child .zshrc -- generated, do not edit.

# 1. Load the user's real interactive config untouched, so existing tools,
#    aliases, prompt and completions all behave exactly as normal.
if [[ -n ${WARREN_REAL_ZDOTDIR:-} && -f $WARREN_REAL_ZDOTDIR/.zshrc ]]; then
  source $WARREN_REAL_ZDOTDIR/.zshrc
fi

# 2. Live reflection of the parent's config. The parent rewrites a per-project
#    snapshot; we re-source it whenever its mtime changes, so new values appear
#    (and removed ones are unset) at the next prompt.
zmodload -F zsh/stat b:zstat 2>/dev/null
typeset -g __warren_env_mtime=""
__warren_reload() {
  [[ -n ${WARREN_ENV_FILE:-} && -r $WARREN_ENV_FILE ]] || return 0
  local -a st
  zstat -A st +mtime -- $WARREN_ENV_FILE 2>/dev/null || return 0
  if [[ $st[1] != $__warren_env_mtime ]]; then
    source $WARREN_ENV_FILE
    __warren_env_mtime=$st[1]
  fi
}
autoload -Uz add-zsh-hook
add-zsh-hook precmd __warren_reload
__warren_reload   # apply immediately for the first prompt

# 3. find-command: pick a command with fzf and INSERT it at the cursor without
#    running it. $RHOST, $PASS etc. stay as literal variable names.
__warren_find_command() {
  local bin=${WARREN_BIN:-warren}
  local sel
  sel=$($bin find-command --print 2>/dev/null)
  if [[ -n $sel ]]; then
    LBUFFER+=$sel
  fi
  zle reset-prompt
}
zle -N __warren_find_command
# Ctrl-o inserts a command template at the prompt.
bindkey '^O' __warren_find_command
"#;

/// Write the generated ZDOTDIR files. Idempotent.
pub fn ensure() -> Result<()> {
    config::ensure_layout()?;
    let dir = paths::zdotdir()?;
    config::atomic_write(&dir.join(".zshenv"), ZSHENV.as_bytes())?;
    config::atomic_write(&dir.join(".zshrc"), ZSHRC.as_bytes())?;
    Ok(())
}
