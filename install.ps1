# Glide installer for Windows.
#
#   irm https://raw.githubusercontent.com/Suvrakar/glide/main/install.ps1 | iex
#
# Downloads the latest release zip, verifies it against the release's SHA256SUMS,
# extracts glide.exe to $env:LOCALAPPDATA\glide\bin (or $env:GLIDE_INSTALL_DIR) and
# adds that folder to your user PATH. Needs no administrator rights.
#
# Environment:
#   GLIDE_VERSION          release tag to install, e.g. v0.2.0 (default: latest)
#   GLIDE_INSTALL_DIR      install directory
#   GLIDE_INSTALL_DRY_RUN  set to 1 to print what would happen without downloading

function Install-Glide {
    # Scoped to this function, so `irm | iex` doesn't change the caller's session.
    $ErrorActionPreference = 'Stop'
    Set-StrictMode -Version Latest
    $Repo = 'Suvrakar/glide'

    $arch = $env:PROCESSOR_ARCHITECTURE
    if ($arch -ne 'AMD64') {
        # ARM64 Windows can run the x64 build under emulation.
        if ($arch -eq 'ARM64') {
            Write-Host "No native ARM64 build yet; installing the x64 build (runs under emulation)."
        } else {
            throw "Unsupported architecture '$arch'. Build from source instead (see the README)."
        }
    }
    $target = 'x86_64-pc-windows-msvc'
    $asset = "glide-$target.zip"

    $version = if ($env:GLIDE_VERSION) { $env:GLIDE_VERSION } else { 'latest' }
    $baseUrl = if ($version -eq 'latest') {
        "https://github.com/$Repo/releases/latest/download"
    } else {
        "https://github.com/$Repo/releases/download/$version"
    }
    $installDir = if ($env:GLIDE_INSTALL_DIR) { $env:GLIDE_INSTALL_DIR } else { Join-Path $env:LOCALAPPDATA 'glide\bin' }

    if ($env:GLIDE_INSTALL_DRY_RUN -eq '1') {
        Write-Host "target:      $target"
        Write-Host "download:    $baseUrl/$asset"
        Write-Host "checksums:   $baseUrl/SHA256SUMS"
        Write-Host "install to:  $installDir\glide.exe"
        return
    }

    [Net.ServicePointManager]::SecurityProtocol = [Net.ServicePointManager]::SecurityProtocol -bor [Net.SecurityProtocolType]::Tls12

    $tmp = Join-Path ([IO.Path]::GetTempPath()) ("glide-install-" + [Guid]::NewGuid())
    New-Item -ItemType Directory -Path $tmp | Out-Null
    try {
        $zip = Join-Path $tmp $asset
        $sums = Join-Path $tmp 'SHA256SUMS'
        Write-Host "Downloading $asset ..."
        Invoke-WebRequest -UseBasicParsing -Uri "$baseUrl/$asset" -OutFile $zip
        Invoke-WebRequest -UseBasicParsing -Uri "$baseUrl/SHA256SUMS" -OutFile $sums

        $expected = $null
        foreach ($line in Get-Content $sums) {
            $parts = $line -split '\s+', 2
            if ($parts.Count -eq 2 -and $parts[1].TrimStart('*') -eq $asset) { $expected = $parts[0].ToLowerInvariant() }
        }
        if (-not $expected) { throw "$asset is not listed in SHA256SUMS" }
        $actual = (Get-FileHash -Algorithm SHA256 -Path $zip).Hash.ToLowerInvariant()
        if ($actual -ne $expected) { throw "Checksum mismatch for ${asset}: expected $expected, got $actual" }
        Write-Host "Checksum OK."

        Expand-Archive -Path $zip -DestinationPath $tmp -Force
        New-Item -ItemType Directory -Force -Path $installDir | Out-Null
        try {
            Copy-Item -Force (Join-Path $tmp "glide-$target\glide.exe") (Join-Path $installDir 'glide.exe')
        } catch {
            throw "Could not write $installDir\glide.exe ($($_.Exception.Message)). If glide is running (e.g. as an MCP server), close it and retry."
        }
    } finally {
        Remove-Item -Recurse -Force $tmp -ErrorAction SilentlyContinue
    }

    Write-Host "Installed glide to $installDir\glide.exe"

    $userPath = [Environment]::GetEnvironmentVariable('Path', 'User')
    $entries = if ($userPath) { $userPath -split ';' } else { @() }
    if ($entries -notcontains $installDir) {
        $newPath = if ($userPath) { "$userPath;$installDir" } else { $installDir }
        [Environment]::SetEnvironmentVariable('Path', $newPath, 'User')
        $env:Path = "$env:Path;$installDir"
        Write-Host "Added $installDir to your user PATH. Open a new terminal to use 'glide'."
    }
}

Install-Glide
