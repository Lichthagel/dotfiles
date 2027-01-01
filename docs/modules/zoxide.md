# zoxide

- Platforms: Linux and Windows
- Selected by default: No
- Installs zoxide and initializes `z` and `zi` in Bash, Zsh, and PowerShell
  when the corresponding shell module is applied.

`zh [keywords...]` jumps to the highest-ranked matching directory in zoxide's
history under the current directory. `zr [keywords...]` searches under the
current Git worktree root, so it can also jump between sibling directories.
`zr` requires Git and a current location inside a worktree. Either command
can be called without keywords and leaves the current directory unchanged
when there is no match in scope.
