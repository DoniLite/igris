# Installs the latest Igris release for the current user on Windows.
#
#   irm https://github.com/DoniLite/igris/releases/latest/download/install.ps1 | iex
#
# Environment overrides:
#   IGRIS_INSTALL_DIR      install directory (default: %LOCALAPPDATA%\Programs\Igris)
#   IGRIS_RELEASE_SOURCE   release download prefix (default: the latest GitHub release)
#   IGRIS_NO_PATH_UPDATE   set to 1 to leave the user PATH unchanged

$ErrorActionPreference = 'Stop'
$ProgressPreference = 'SilentlyContinue'

$DefaultSource = 'https://github.com/DoniLite/igris/releases/latest/download'
$Source = if ($env:IGRIS_RELEASE_SOURCE) { $env:IGRIS_RELEASE_SOURCE.TrimEnd('/') } else { $DefaultSource }
$InstallDir = if ($env:IGRIS_INSTALL_DIR) { $env:IGRIS_INSTALL_DIR } else { Join-Path $env:LOCALAPPDATA 'Programs\Igris' }

$arch = $env:PROCESSOR_ARCHITECTURE
if ($arch -ne 'AMD64' -and $arch -ne 'ARM64') {
    throw "Igris releases do not cover the $arch architecture."
}
# Windows on ARM runs the x64 build through emulation.
$Asset = 'igris-x86_64-pc-windows-msvc.exe'

$work = Join-Path ([IO.Path]::GetTempPath()) ("igris-install-" + [Guid]::NewGuid())
New-Item -ItemType Directory -Path $work | Out-Null
try {
    foreach ($name in @('SHA256SUMS', 'VERSION', $Asset)) {
        Invoke-WebRequest -UseBasicParsing -Uri "$Source/$name" -OutFile (Join-Path $work $name)
    }
    $sums = @{}
    foreach ($line in Get-Content (Join-Path $work 'SHA256SUMS')) {
        $parts = $line -split '\s+', 2
        if ($parts.Count -eq 2) { $sums[$parts[1].TrimStart('*')] = $parts[0].ToLowerInvariant() }
    }
    foreach ($name in @('VERSION', $Asset)) {
        if (-not $sums.ContainsKey($name)) { throw "SHA256SUMS does not list $name." }
        $actual = (Get-FileHash -Algorithm SHA256 (Join-Path $work $name)).Hash.ToLowerInvariant()
        if ($actual -ne $sums[$name]) { throw "$name does not match its checksum in SHA256SUMS; refusing it." }
    }
    $version = (Get-Content (Join-Path $work 'VERSION') -TotalCount 1).Trim()
    Write-Host "Checksums of Igris $version verified."

    if ($Source -eq $DefaultSource) {
        $gh = Get-Command gh -ErrorAction SilentlyContinue
        if ($gh) { & gh auth status *> $null }
        if ($gh -and $LASTEXITCODE -ne 0) {
            Write-Host "Note: build provenance not checked (gh is not signed in; run 'gh auth login' to check it)."
        } elseif ($gh) {
            & gh attestation verify (Join-Path $work $Asset) --repo DoniLite/igris | Out-Null
            if ($LASTEXITCODE -ne 0) { throw "gh could not verify the build provenance of $Asset; refusing it." }
            Write-Host 'Build provenance verified with gh.'
        } else {
            Write-Host 'Note: build provenance not checked (install the GitHub CLI `gh` to check it).'
        }
    }

    New-Item -ItemType Directory -Force -Path $InstallDir | Out-Null
    $target = Join-Path $InstallDir 'igris.exe'
    $old = "$target.old"
    if (Test-Path $old) { Remove-Item -Force $old -ErrorAction SilentlyContinue }
    # A running igris.exe cannot be overwritten but can be renamed.
    if (Test-Path $target) { Move-Item -Force $target $old }
    Copy-Item (Join-Path $work $Asset) $target
    Write-Host "Installed Igris $version at $target"

    if ($env:IGRIS_NO_PATH_UPDATE -ne '1') {
        $userPath = [Environment]::GetEnvironmentVariable('Path', 'User')
        $entries = @($userPath -split ';' | Where-Object { $_ })
        if ($entries -notcontains $InstallDir) {
            [Environment]::SetEnvironmentVariable('Path', (($entries + $InstallDir) -join ';'), 'User')
            Write-Host "Added $InstallDir to your user PATH; open a new terminal to use it."
        }
    }
    Write-Host 'Next: igris setup (preview), igris setup --apply, then igris space start.'
} finally {
    Remove-Item -Recurse -Force $work -ErrorAction SilentlyContinue
}
