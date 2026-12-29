# Run from PowerShell on Windows. By default this only builds and tests.
[CmdletBinding()]
param(
    [string]$MakeNsis = 'makensis.exe',
    [switch]$WithAndroid,
    [switch]$Publish,
    [string]$GitHubCommand = 'gh',
    [string]$Notes
)
$ErrorActionPreference = 'Stop'
$repo = 'mehrab3d/WinIsland'
$originalFlags = $env:CARGO_ENCODED_RUSTFLAGS
Push-Location -LiteralPath (Join-Path $PSScriptRoot '..')
try {
    $metadata = cargo metadata --no-deps --format-version 1 --locked | ConvertFrom-Json
    if ($LASTEXITCODE -ne 0) { throw 'Could not read Cargo.toml.' }
    $version = ($metadata.packages | Where-Object name -eq 'winisland').version
    if ($version -notmatch '^\d+\.\d+\.\d+$') { throw 'Expected a stable x.y.z version.' }
    $tag = "v$version"
    if ($Publish) {
        if (-not $Notes) { throw 'Provide -Notes with the changes for this release.' }
        $changes = git status --porcelain
        if ($LASTEXITCODE -ne 0 -or $changes) { throw 'Commit the intended release changes first.' }
        $head = git rev-parse HEAD
        $remote = git ls-remote --exit-code "https://github.com/$repo.git" refs/heads/main
        if ($LASTEXITCODE -ne 0 -or ($remote -split '\s+')[0] -ne $head) {
            throw 'Push this commit to the WinIsland main branch before publishing.'
        }
        $latest = & $GitHubCommand release list -R $repo --limit 100 --json 'tagName,isLatest' | ConvertFrom-Json
        if ($LASTEXITCODE -ne 0) { throw 'Could not check previous releases.' }
        foreach ($release in $latest) {
            if ($release.isLatest -and [version]$release.tagName.TrimStart('v') -ge [version]$version) {
                throw 'Increase the version in Cargo.toml and update Cargo.lock before publishing.'
            }
        }
    }

    cargo fmt --check
    if ($LASTEXITCODE -ne 0) { throw 'Formatting check failed.' }
    cargo test --locked
    if ($LASTEXITCODE -ne 0) { throw 'Tests failed.' }

    # Keep local Rust toolchain paths out of published panic messages.
    $cargoHome = if ($env:CARGO_HOME) { $env:CARGO_HOME } else { Join-Path $HOME '.cargo' }
    $rustupHome = if ($env:RUSTUP_HOME) { $env:RUSTUP_HOME } else { Join-Path $HOME '.rustup' }
    $env:CARGO_ENCODED_RUSTFLAGS = @("--remap-path-prefix=$cargoHome=/cargo", "--remap-path-prefix=$rustupHome=/rustup") -join [char]31
    cargo build --release --locked --target-dir target
    if ($LASTEXITCODE -ne 0) { throw 'Release build failed.' }
    & $MakeNsis '/V2' "/DVERSION=$version" 'installer.nsi'
    if ($LASTEXITCODE -ne 0) { throw 'Could not create the installer.' }
    $setup = Get-Item -LiteralPath '.\WinIsland-Setup.exe'
    if ($setup.VersionInfo.FileVersion -ne $version) { throw 'Incorrect installer version.' }
    $hash = (Get-FileHash -LiteralPath $setup.FullName -Algorithm SHA256).Hash.ToLowerInvariant()
    Write-Output "$tag  $hash  $($setup.FullName)"
    if ($WithAndroid -or $Publish) {
        & "$PSScriptRoot\android-release.ps1" -Version $version
        $apk = Get-Item -LiteralPath '.\WinIsland-Receiver.apk'
    }
    if ($Publish) {
        if ((git rev-parse HEAD) -ne $head -or (git status --porcelain)) { throw 'Source changed during the build.' }
        & $GitHubCommand release create $tag $setup.FullName $apk.FullName -R $repo --target $head --title "WinIsland $tag" --notes $Notes --latest
        if ($LASTEXITCODE -ne 0) { throw 'GitHub release failed.' }
    }
} finally {
    $env:CARGO_ENCODED_RUSTFLAGS = $originalFlags
    Pop-Location
}
