# Twominal's shell integration for zsh, installed as .zshenv in the directory Twominal sets as
# ZDOTDIR. zsh reads it first; it gives zsh back the user's own ZDOTDIR and .zshenv, so the rest
# of the user's startup files load as usual. Nothing here changes the user's files (C-05).

typeset -g __twominal_dir=$ZDOTDIR
if [[ -n ${TWOMINAL_ZDOTDIR+set} ]]; then
  ZDOTDIR=$TWOMINAL_ZDOTDIR
else
  unset ZDOTDIR
fi
unset TWOMINAL_ZDOTDIR

# Kept in the shell, never exported: programs, nested shells and remote hosts must not see it.
typeset -g __twominal_token=${TWOMINAL_TOKEN-}
unset TWOMINAL_TOKEN
# A private tab: the integration turns the history file off once the startup files have run.
typeset -g __twominal_private=${TWOMINAL_PRIVATE-}
unset TWOMINAL_PRIVATE

if [[ -f ${ZDOTDIR:-$HOME}/.zshenv ]]; then
  source ${ZDOTDIR:-$HOME}/.zshenv
fi

if [[ -o interactive && -n $__twominal_token ]]; then
  source $__twominal_dir/twominal.zsh
fi
unset __twominal_dir
