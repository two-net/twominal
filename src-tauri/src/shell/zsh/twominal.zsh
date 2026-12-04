# Twominal's shell integration for zsh, loaded from its .zshenv in interactive shells.
#
# It marks where prompts and commands begin and end (OSC 133, A-02), reports PATH whenever it
# changes, for suggestions (SCL-10), its aliases, functions and builtins, for highlighting
# (SCL-21), and the names of its variables, for completion (SCL-30), and the editor `VISUAL` or
# `EDITOR` names (SI-08). It lets the smart command line hand zsh a command to run, or a line to go
# on editing, exactly as shown (SCL-04), or a program to run at the prompt, such as that editor or
# `man` (SCL-63, SCL-64). The prompt itself is never touched (SCL-05).
# The hooks install at the first prompt, after the user's startup files. In a private tab, zsh
# then stops saving its history file (SCL-45).

autoload -Uz is-at-least add-zsh-hook
# add-zle-hook-widget arrived in zsh 5.3; older shells run without integration.
if ! is-at-least 5.3; then
  unset __twominal_token
  return 0
fi

typeset -gi __twominal_ran=0
typeset -g __twominal_path= __twominal_names= __twominal_editor=

# Writes marker $1, with the token and any further parameter $2.
__twominal_mark() {
  builtin printf '\e]133;%s;tw=%s%s\a' "$1" "$__twominal_token" "${2:+;$2}"
}

__twominal_precmd() {
  local ret=$?
  if (( __twominal_ran )); then
    __twominal_mark "D;$ret"
    __twominal_ran=0
  fi
  __twominal_mark A
  if [[ $PATH != "$__twominal_path" ]]; then
    __twominal_path=$PATH
    __twominal_mark P "path=$PATH"
  fi
  if [[ ${VISUAL:-${EDITOR-}} != "$__twominal_editor" ]]; then
    __twominal_editor=${VISUAL:-${EDITOR-}}
    __twominal_mark E "editor=$__twominal_editor"
  fi
  __twominal_report_names
  __twominal_bind
}

# Reports what zsh runs besides the programs on PATH, whenever it changes: the options that change
# how a line reads, then aliases, functions, builtins and suffix aliases, one per line after a
# letter for its kind. Completion's own functions, named `_…`, are left out. Last come the names
# of variables, for completion (SCL-30): exported ones and the user's own, not zsh's internal
# tables. The list is cut at 64 KB.
__twominal_report_names() {
  local -a list
  local name type
  # Read before `emulate`, which resets them.
  [[ -o autocd ]] && list+=(oautocd)
  [[ -o interactivecomments ]] && list+=(ointeractivecomments)
  emulate -L zsh
  list+=(a${^${(k)aliases}} f${^${(k)functions:#_*}} b${^${(k)builtins}} s${^${(k)saliases}})
  for name type in "${(@kv)parameters}"; do
    [[ $type == *(local|undefined|hide)* || $name == __twominal* ]] && continue
    [[ $type == *export* || $type != *special* ]] && list+=(v$name)
  done
  list=(${list:#*[[:cntrl:]]*})
  # Lengths in bytes from here.
  local LC_ALL=C names=${(pj:\n:)list}
  if (( $#names > 65536 )); then
    names=${names[1,65536]}
    names=${names%$'\n'*}$'\nt'
  fi
  [[ $names == "$__twominal_names" ]] && return 0
  __twominal_names=$names
  __twominal_mark N "names=$names"
}

__twominal_preexec() {
  __twominal_ran=1
  __twominal_mark C
}

# The line editor starts reading. Only a new command line counts, not a continuation (PS2) or
# `vared`. PENDING counts what was typed ahead, which zsh reads into the line first.
__twominal_line_init() {
  [[ $CONTEXT == start ]] || return 0
  __twominal_bind
  __twominal_mark B "pending=$PENDING"
}

# ESC [ 5000 ~, then the command, then ESC [ 201 ~: runs the command through the user's own
# accept-line, so history and wrappers see it as typed. Should zsh's line hold text typed ahead,
# the command is added to it instead, and nothing runs that the screen did not show.
__twominal_run() {
  emulate -L zsh
  local text
  zle .bracketed-paste text
  if [[ -n $BUFFER ]]; then
    LBUFFER+=$text
    return 0
  fi
  BUFFER=$text
  CURSOR=$#BUFFER
  zle accept-line
}

# ESC [ 5001 ~, then the text before the cursor and the text after it, each ended by
# ESC [ 201 ~: zsh's own line editor takes the line over from the smart command line.
__twominal_hand_off() {
  emulate -L zsh
  local before after
  zle .bracketed-paste before
  zle .bracketed-paste after
  LBUFFER+=$before
  RBUFFER=$after$RBUFFER
}

# ESC [ 5002 ~, then a command, then ESC [ 201 ~: runs the command at the prompt with the
# terminal, such as the user's editor or `man` (SCL-63, SCL-64), with the user's own options,
# then marks R and draws the prompt again where it was. The line stays empty for the smart command
# line, which takes back its own. As zsh's edit-command-line does, the program gets the terminal
# for input, which a widget otherwise reads as /dev/null, and no bracketed paste.
__twominal_program() {
  local __twominal_command
  zle .bracketed-paste __twominal_command
  (( $+zle_bracketed_paste )) && builtin print -rn -- "$zle_bracketed_paste[2]"
  eval "$__twominal_command" </dev/tty
  (( $+zle_bracketed_paste )) && builtin print -rn -- "$zle_bracketed_paste[1]"
  __twominal_mark R
  zle .reset-prompt
}

# Bound again at every prompt, in case a plugin rebuilt the keymaps.
__twominal_bind() {
  local keymap
  for keymap in emacs viins vicmd; do
    builtin bindkey -M $keymap '\e[5000~' __twominal_run
    builtin bindkey -M $keymap '\e[5001~' __twominal_hand_off
    builtin bindkey -M $keymap '\e[5002~' __twominal_program
  done
}

__twominal_init() {
  add-zsh-hook -d precmd __twominal_init
  # Without a history file zsh keeps this shell's commands in memory only.
  [[ -n $__twominal_private ]] && unset HISTFILE
  zle -N __twominal_run
  zle -N __twominal_hand_off
  zle -N __twominal_program
  autoload -Uz add-zle-hook-widget
  add-zle-hook-widget line-init __twominal_line_init
  add-zsh-hook preexec __twominal_preexec
  # First, so the status is the command's and the prompt begins before anything else prints.
  precmd_functions=(__twominal_precmd ${precmd_functions:#__twominal_precmd})
  __twominal_precmd
}

add-zsh-hook precmd __twominal_init
