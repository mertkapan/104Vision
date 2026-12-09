$ErrorActionPreference = "Stop"

$workspaceRoot = (Resolve-Path (Join-Path $PSScriptRoot "..")).Path
$nodeModulesRoot = Join-Path $workspaceRoot "apps\desktop\node_modules"
$outputDir = Join-Path $workspaceRoot "docs\licenses"
$outputPath = Join-Path $outputDir "dependency-inventory.md"

Push-Location $workspaceRoot
try {
    $cargoOutput = & cargo metadata --format-version 1 --locked
    if ($LASTEXITCODE -ne 0) { throw "cargo metadata failed with exit code $LASTEXITCODE" }
    $cargoMetadata = ($cargoOutput -join "`n") | ConvertFrom-Json

    $targetTree = & cargo tree -p vision-desktop -e normal --target x86_64-pc-windows-gnu --format "{p}|{l}" --locked
    if ($LASTEXITCODE -ne 0) { throw "cargo tree failed with exit code $LASTEXITCODE" }
}
finally {
    Pop-Location
}

$thirdPartyCargo = @($cargoMetadata.packages | Where-Object { $_.source }) | Sort-Object name, version, license
$runtimeGraph = @{}
foreach ($line in $targetTree) {
    if ($line -match "([A-Za-z0-9_-]+) v([^\s|]+)(?: \([^)]*\))?\|([^\s|].*)$") {
        $name = $Matches[1]
        $version = $Matches[2]
        $license = $Matches[3].Trim()
        $runtimeGraph["$name@$version"] = [pscustomobject]@{
            Name = $name
            Version = $version
            License = if ($license) { $license } else { "MISSING" }
        }
    }
}

$npmPackages = @{}
if (Test-Path -LiteralPath $nodeModulesRoot) {
    Get-ChildItem -LiteralPath $nodeModulesRoot -Filter package.json -File -Recurse -ErrorAction SilentlyContinue | ForEach-Object {
        try {
            $package = Get-Content -LiteralPath $_.FullName -Raw | ConvertFrom-Json
            if (-not $package.name) { return }
            $license = if ($package.license -is [string]) {
                $package.license
            } elseif ($package.license.type) {
                $package.license.type
            } else {
                "MISSING"
            }
            $key = "$($package.name)@$($package.version)"
            $npmPackages[$key] = [pscustomobject]@{
                Name = $package.name
                Version = $package.version
                License = $license
            }
        } catch {
            Write-Warning "Could not parse package metadata: $($_.FullName)"
        }
    }
}

$cargoRows = $thirdPartyCargo | ForEach-Object {
    $license = if ($_.license) { $_.license } else { "MISSING" }
    $source = if ($_.source -like "registry+*") { "crates.io" } else { $_.source }
    "| ``$($_.name)`` | $($_.version) | $license | $source |"
}
$runtimeRows = $runtimeGraph.Values | Sort-Object Name, Version | ForEach-Object {
    "| ``$($_.Name)`` | $($_.Version) | $($_.License) |"
}
$npmRows = $npmPackages.Values | Sort-Object Name, Version | ForEach-Object {
    "| ``$($_.Name)`` | $($_.Version) | $($_.License) | npm |"
}

$document = @(
    "# Dependency license inventory",
    "",
    "Generated: $(Get-Date -Format 'yyyy-MM-dd'). Regenerate with ``scripts/update-third-party-inventory.ps1`` after changing dependency locks.",
    "",
    "This report captures declared package metadata; it is not a legal compatibility decision and does not replace source notices. Cargo's all-target package list includes optional and platform-specific packages. The Windows runtime graph is the normal dependency closure of ``vision-desktop`` for ``x86_64-pc-windows-gnu``. The npm list includes named package manifests currently installed under ``apps/desktop/node_modules``.",
    "",
    "## Rust packages available across Cargo targets",
    "",
    "| Package | Version | Declared license | Source |",
    "| --- | --- | --- | --- |"
) + @($cargoRows) + @(
    "",
    "## Windows application runtime dependency graph",
    "",
    "| Package | Version | Declared license |",
    "| --- | --- | --- |"
) + @($runtimeRows) + @(
    "",
    "## Installed npm packages",
    "",
    "| Package | Version | Declared license | Source |",
    "| --- | --- | --- | --- |"
) + @($npmRows) + @(
    "",
    "First-party Rust workspace packages are covered by the root Apache-2.0 license. Third-party terms remain separate; see ``THIRD_PARTY_NOTICES.md``. External FFmpeg builds, media codecs, model weights, and vendor SDKs are not enumerated by this package metadata report."
)

New-Item -ItemType Directory -Path $outputDir -Force | Out-Null
Set-Content -LiteralPath $outputPath -Value $document -Encoding utf8
Write-Output "Wrote $outputPath"
Write-Output "Cargo third-party packages: $($thirdPartyCargo.Count)"
Write-Output "Windows runtime graph packages: $($runtimeGraph.Count)"
Write-Output "Installed npm packages: $($npmPackages.Count)"
Write-Output "Cargo packages without license metadata: $(@($thirdPartyCargo | Where-Object { -not $_.license -and -not $_.license_file }).Count)"
Write-Output "Runtime packages without license metadata: $(@($runtimeGraph.Values | Where-Object License -eq 'MISSING').Count)"
Write-Output "npm packages without license metadata: $(@($npmPackages.Values | Where-Object License -eq 'MISSING').Count)"
