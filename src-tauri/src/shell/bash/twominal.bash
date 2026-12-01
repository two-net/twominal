# Twominal's shell integration for bash, run as the --init-file of an interactive shell.
#
# bash reads no startup file of its own then, so this one first reads the files a login shell
# reads, since Twominal starts the user's shell as a login shell (SI-01). Then it marks where
# prompts and commands begin and end (OSC 133, A-02), and reports PATH whenever it changes, for
# suggestions (SCL-10). The smart command line types its commands into readline (SCL-04). The prompt looks as before (SCL-05): only an invisible mark goes at the
# end of PS1.

# Kept in the shell, never exported: programs, nested shells and remote hosts must not see it.
__twominal_token=${TWOMINAL_TOKEN-}
unset TWOMINAL_TOKEN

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

if [ -n "$__twominal_token" ]; then
  # The end of the prompt: the line editor waits for input.
  __twominal_b='\[\033]133;B;tw='$__twominal_token'\007\]'
  __twominal_prompted=
  __twominal_path=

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
    return $ret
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

  # bash 4.4 and later print PS0 as a command starts.
  if [ "${BASH_VERSINFO[0]}" -gt 4 ] || { [ "${BASH_VERSINFO[0]}" -eq 4 ] && [ "${BASH_VERSINFO[1]}" -ge 4 ]; }; then
    PS0=${PS0-}'\033]133;C;tw='$__twominal_token'\007'
  fi
fi
