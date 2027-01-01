zoxide init powershell | Out-String | Invoke-Expression

function Invoke-DotfilesZoxideJump($Base, $Keywords) {
    $current = $PWD.ProviderPath
    $prefix = $Base.Replace('\', '/').TrimEnd('/') + '/'
    $matches = zoxide query --list --exclude $current -- @Keywords
    if ($LASTEXITCODE -ne 0) { return }

    foreach ($candidate in $matches) {
        $normalized = $candidate.Replace('\', '/')
        if ($normalized.StartsWith($prefix, [StringComparison]::OrdinalIgnoreCase) -and
            $normalized.Length -gt $prefix.Length) {
            Set-Location -LiteralPath $candidate
            return
        }
    }

    Write-Error "zoxide: no match inside $Base"
}

function zh {
    if ($PWD.Provider.Name -ne 'FileSystem') {
        Write-Error 'zoxide: the current location is not a filesystem directory'
        return
    }
    Invoke-DotfilesZoxideJump -Base $PWD.ProviderPath -Keywords $args
}

function zr {
    if ($PWD.Provider.Name -ne 'FileSystem') {
        Write-Error 'zoxide: the current location is not a filesystem directory'
        return
    }
    $root = git rev-parse --show-toplevel
    if ($LASTEXITCODE -ne 0 -or -not $root) { return }
    Invoke-DotfilesZoxideJump -Base $root -Keywords $args
}
