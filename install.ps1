$ErrorActionPreference = "Stop"

$Repo = "PierpaoloPernici/bexe"
$Version = if ([string]::IsNullOrWhiteSpace($env:BEXE_VERSION)) { "latest" } else { $env:BEXE_VERSION.Trim() }

if ($Version -eq "latest") {
    $BaseUrl = "https://github.com/$Repo/releases/latest/download"
} else {
    $Tag = if ($Version.StartsWith("v")) { $Version } else { "v$Version" }
    $BaseUrl = "https://github.com/$Repo/releases/download/$Tag"
}

$InstallDir = if ([string]::IsNullOrWhiteSpace($env:BEXE_INSTALL_DIR)) {
    if ([string]::IsNullOrWhiteSpace($env:LOCALAPPDATA)) {
        throw "LOCALAPPDATA is not set and BEXE_INSTALL_DIR was not provided."
    }
    Join-Path $env:LOCALAPPDATA "bexe\bin"
} else {
    $env:BEXE_INSTALL_DIR.Trim()
}

$ArchiveName = "bexe-x86_64-pc-windows-msvc.zip"
$ArchiveUrl = "$BaseUrl/$ArchiveName"
$SumsUrl = "$BaseUrl/SHA256SUMS.txt"

$TempDir = Join-Path ([System.IO.Path]::GetTempPath()) ("bexe-install-" + [System.Guid]::NewGuid().ToString("N"))
New-Item -ItemType Directory -Path $TempDir -Force | Out-Null

try {
    if ([Enum]::IsDefined([Net.SecurityProtocolType], "Tls12")) {
        if (([Net.ServicePointManager]::SecurityProtocol -band [Net.SecurityProtocolType]::Tls12) -eq 0) {
            [Net.ServicePointManager]::SecurityProtocol = [Net.ServicePointManager]::SecurityProtocol -bor [Net.SecurityProtocolType]::Tls12
        }
    }

    $ArchivePath = Join-Path $TempDir $ArchiveName
    $SumsPath = Join-Path $TempDir "SHA256SUMS.txt"

    Write-Host "Downloading $ArchiveName ($Version)..."
    Invoke-WebRequest -Uri $ArchiveUrl -OutFile $ArchivePath -UseBasicParsing
    Invoke-WebRequest -Uri $SumsUrl -OutFile $SumsPath -UseBasicParsing

    $ExpectedHash = $null
    foreach ($Line in (Get-Content -LiteralPath $SumsPath)) {
        $Trimmed = $Line.Trim()
        if ([string]::IsNullOrWhiteSpace($Trimmed) -or $Trimmed.StartsWith("#")) {
            continue
        }
        if ($Trimmed -match '^([0-9a-fA-F]{64})\s+\*?(?:\./)?(.+)$') {
            $HashPart = $Matches[1]
            $FilePart = $Matches[2].Trim()
            if ($FilePart -eq $ArchiveName) {
                $ExpectedHash = $HashPart
                break
            }
        }
    }

    if (-not $ExpectedHash) {
        throw "Checksum entry for '$ArchiveName' not found in SHA256SUMS.txt."
    }

    $ActualHash = (Get-FileHash -LiteralPath $ArchivePath -Algorithm SHA256).Hash
    if ($ActualHash -ine $ExpectedHash) {
        throw "SHA256 checksum mismatch for '$ArchiveName'. Expected '$ExpectedHash', got '$ActualHash'."
    }

    $ExtractDir = Join-Path $TempDir "extract"
    Expand-Archive -LiteralPath $ArchivePath -DestinationPath $ExtractDir -Force

    $ExeItem = Get-ChildItem -LiteralPath $ExtractDir -Filter "bexe.exe" -File -Recurse | Select-Object -First 1
    if (-not $ExeItem) {
        throw "Could not find 'bexe.exe' in downloaded archive '$ArchiveName'."
    }

    if (-not (Test-Path -LiteralPath $InstallDir)) {
        New-Item -ItemType Directory -Path $InstallDir -Force | Out-Null
    }

    $TargetExe = Join-Path $InstallDir "bexe.exe"
    Copy-Item -LiteralPath $ExeItem.FullName -Destination $TargetExe -Force

    $NormalizedInstall = $InstallDir.Trim().TrimEnd('\', '/')
    $UserPath = [Environment]::GetEnvironmentVariable("Path", "User")
    $UserEntries = @()
    if (-not [string]::IsNullOrWhiteSpace($UserPath)) {
        $UserEntries = $UserPath -split ';' | Where-Object { -not [string]::IsNullOrWhiteSpace($_) }
    }

    $InUserPath = $false
    foreach ($Entry in $UserEntries) {
        if ($Entry.Trim().TrimEnd('\', '/') -ieq $NormalizedInstall) {
            $InUserPath = $true
            break
        }
    }

    if (-not $InUserPath) {
        $NewUserPath = if ($UserEntries.Count -eq 0) {
            $InstallDir
        } else {
            ($UserPath.TrimEnd(';') + ";" + $InstallDir)
        }
        [Environment]::SetEnvironmentVariable("Path", $NewUserPath, "User")
        Write-Host "Added '$InstallDir' to your User PATH."
    }

    $SessionEntries = @()
    if (-not [string]::IsNullOrWhiteSpace($env:PATH)) {
        $SessionEntries = $env:PATH -split ';' | Where-Object { -not [string]::IsNullOrWhiteSpace($_) }
    }

    $InSessionPath = $false
    foreach ($Entry in $SessionEntries) {
        if ($Entry.Trim().TrimEnd('\', '/') -ieq $NormalizedInstall) {
            $InSessionPath = $true
            break
        }
    }

    if (-not $InSessionPath) {
        $env:PATH = if ([string]::IsNullOrWhiteSpace($env:PATH)) {
            $InstallDir
        } else {
            ($env:PATH.TrimEnd(';') + ";" + $InstallDir)
        }
    }

    Write-Host ""
    Write-Host "Installed bexe to $TargetExe"
    & $TargetExe --version
    Write-Host ""
    Write-Host "Next steps:"
    Write-Host "  bexe init                  Save your Basalt path globally"
    Write-Host "  cd <basalt-root>; bexe     Run inside a Basalt root (zero-config)"
} finally {
    if (Test-Path -LiteralPath $TempDir) {
        Remove-Item -LiteralPath $TempDir -Recurse -Force -ErrorAction SilentlyContinue
    }
}
