# Publish just the committed static site, without switching the working branch.
$ErrorActionPreference = 'Stop'
Push-Location (Join-Path $PSScriptRoot '..')
try {
    $pending = git status --porcelain -- website/public
    if ($LASTEXITCODE -ne 0) { throw 'Unable to read git status.' }
    if ($pending) { throw 'Commit website/public changes before publishing.' }

    $siteCommit = git subtree split --prefix=website/public HEAD
    if ($LASTEXITCODE -ne 0 -or $siteCommit -notmatch '^[a-f0-9]{40,64}$') {
        throw 'Unable to split the website tree. Check that git subtree is available.'
    }
    git push origin "${siteCommit}:refs/heads/gh-pages"
    if ($LASTEXITCODE -ne 0) { throw 'Failed to push gh-pages.' }
}
finally {
    Pop-Location
}
