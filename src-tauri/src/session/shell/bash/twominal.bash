# Twominal's shell integration for bash, run as the --init-file of an interactive shell.
#
# bash reads no startup file of its own then, so this one first reads the files a login shell
# reads, since Twominal starts the user's shell as a login shell (SI-01). Then it marks where
# prompts and commands begin and end (OSC 133, A-02), and reports PATH whenever it changes, for
# suggestions (SCL-10), its aliases, functions and builtins, for highlighting (SCL-21), and the
# names of its variables, for completion (SCL-30), and the editor `VISUAL` or `EDITOR` names
# (SI-08). The smart command line types its commands into readline (SCL-04), and has bash run a
# program at the prompt, such as that editor or `man`, from a file it names at launch (SCL-63,
# SCL-64). The prompt looks as before (SCL-05): only an invisible mark goes at the end of PS1. In
# a private tab, bash keeps no history file (SCL-45).

# Kept in the shell, never exported: programs, nested shells and remote hosts must not see it.
__twominal_token=${TWOMINAL_TOKEN-}
unset TWOMINAL_TOKEN
__twominal_private=${TWOMINAL_PRIVATE-}
unset TWOMINAL_PRIVATE
__twominal_program_file=${TWOMINAL_PROGRAM-}
unset TWOMINAL_PROGRAM

if [ -r /etc/profile ]; then
  . /etc/profile
fi
for __twominal_file in "$HOME/.bash_profile" "$HOME/.bash_login" "$HOME/.profile"; do
  if [ -r "$__twominal_file" ]; then
    . "$__twominal_file"
    break
  fi
done
unset __twominal_file

# After the startup files, which may set it. Unset, it would send `history -a` to ~/.history.
if [ -n "$__twominal_private" ]; then
  HISTFILE=/dev/null
fi

if [ -n "$__twominal_token" ]; then
  # The end of the prompt: the line editor waits for input.
  __twominal_b='\[\033]133;B;tw='$__twominal_token'\007\]'
  __twominal_prompted=
  __twominal_path=
  __twominal_names=
  __twominal_editor=

  __twominal_mark() {
    builtin printf '\033]133;%s;tw=%s\007' "$1" "$__twominal_token"
  }

  # First among the prompt commands: the status is still the command's, and the user's prompt
  # commands see it too.
  __twominal_before() {
    local ret=$?
    if [ -n "$__twominal_prompted" ]; then
      __twominal_mark "D;$ret"
    fi
    __twominal_prompted=1
    __twominal_mark A
    if [ "$PATH" != "$__twominal_path" ]; then
      __twominal_path=$PATH
      builtin printf '\033]133;P;tw=%s;path=%s\007' "$__twominal_token" "$PATH"
    fi
    if [ "${VISUAL:-${EDITOR-}}" != "$__twominal_editor" ]; then
      __twominal_editor=${VISUAL:-${EDITOR-}}
      builtin printf '\033]133;E;tw=%s;editor=%s\007' "$__twominal_token" "$__twominal_editor"
    fi
    __twominal_report_names
    return $ret
  }

  # Reports what bash runs besides the programs on PATH, whenever it changes: the options that
  # change how a line reads, then aliases, functions and builtins, one per line after a letter
  # for its kind. Completion's own functions, named `_…`, are left out. Last come the names of
  # variables, for completion (SCL-30). The list is cut at 64 KB. bash 3.2 has no autocd.
  __twominal_report_names() {
    local names
    names=$(
      builtin shopt -q autocd 2>/dev/null && builtin echo oautocd
      builtin shopt -q interactive_comments && builtin echo ointeractivecomments
      builtin compgen -A alias -P a
      builtin compgen -A function -X '_*' -P f
      builtin compgen -A enabled -P b
      builtin compgen -v -X '__twominal*' -P v
    )
    # Lengths in bytes from here.
    local LC_ALL=C
    if [ ${#names} -gt 65536 ]; then
      names=${names:0:65536}
      names=${names%$'\n'*}$'\nt'
    fi
    if [ "$names" != "$__twominal_names" ]; then
      __twominal_names=$names
      builtin printf '\033]133;N;tw=%s;names=%s\007' "$__twominal_token" "$names"
    fi
  }

  # Last among them, once the user's have set PS1.
  __twominal_after() {
    case $PS1 in
      *"$__twominal_b"*) ;;
      *) PS1=$PS1$__twominal_b ;;
    esac
  }

  case $(declare -p PROMPT_COMMAND 2>/dev/null) in
    # bash 5.1 and later also run each element of an array.
    "declare -a"*)
      PROMPT_COMMAND=(__twominal_before "${PROMPT_COMMAND[@]}" __twominal_after)
      ;;
    *)
      # Lines rather than `;`, which a command ending in `;` would turn into a syntax error.
      PROMPT_COMMAND=$'__twominal_before\n'${PROMPT_COMMAND:+$PROMPT_COMMAND$'\n'}__twominal_after
      ;;
  esac

  # ESC [ 5002 ~: runs the command the session left in its program file at the prompt, with the
  # terminal, such as the user's editor or `man` (SCL-63, SCL-64), then marks R: readline draws
  # the prompt again, its line empty, and the smart command line takes back its own.
  __twominal_program() {
    # readline keeps the terminal as it edits; the program has it as a command run here would.
    local __twominal_tty
    __twominal_tty=$(command stty -g 2>/dev/null)
    command stty icanon echo icrnl 2>/dev/null
    if [ -n "$__twominal_program_file" ] && [ -r "$__twominal_program_file" ]; then
      . "$__twominal_program_file"
    fi
    [ -n "$__twominal_tty" ] && command stty "$__twominal_tty" 2>/dev/null
    __twominal_mark R
  }
  for __twominal_keymap in emacs vi-insert vi-command; do
    if [ "${BASH_VERSINFO[0]}" -ge 4 ]; then
      builtin bind -m "$__twominal_keymap" -x '"\e[5002~": __twominal_program'
    else
      # bash 3.2 finds the command of a key of one or two bytes only: the key types ⌃X ⌃^,
      # which no default binding uses, and that runs it.
      builtin bind -m "$__twominal_keymap" -x '"\C-x\C-^": __twominal_program'
      builtin bind -m "$__twominal_keymap" '"\e[5002~": "\C-x\C-^"'
    fi
  done
  unset __twominal_keymap

  # bash 4.4 and later print PS0 as a command starts.
  if [ "${BASH_VERSINFO[0]}" -gt 4 ] || { [ "${BASH_VERSINFO[0]}" -eq 4 ] && [ "${BASH_VERSINFO[1]}" -ge 4 ]; }; then
    PS0=${PS0-}'\033]133;C;tw='$__twominal_token'\007'
  fi
fi
