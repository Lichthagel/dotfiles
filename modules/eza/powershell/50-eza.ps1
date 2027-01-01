function l {
    param([string]$path = $PWD)
    eza -alh $path
}
function la {
    param([string]$path = $PWD)
    eza -a $path
}
function ll {
    param([string]$path = $PWD)
    eza -l $path
}
function lla {
    param([string]$path = $PWD)
    eza -la $path
}
Set-Alias -Name ls -Value "eza"
function lt {
    param([string]$path = $PWD)
    eza --tree $path
}
