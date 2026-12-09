param(
    [Parameter(Mandatory = $true, Position = 0)]
    [string] $ReferenceDirectory,

    [Parameter(Mandatory = $true, Position = 1)]
    [string] $OutputDirectory,

    [Parameter(Position = 2)]
    [ValidateRange(2, 8)]
    [int] $Scale = 2,

    [Parameter(Position = 3)]
    [ValidateRange(1, 10)]
    [int] $Repetitions = 3
)

$ErrorActionPreference = "Stop"
$allowedExtensions = @(".png", ".jpg", ".jpeg", ".webp", ".bmp", ".tif", ".tiff")
$referenceRoot = (Resolve-Path -LiteralPath $ReferenceDirectory).Path
if (-not (Test-Path -LiteralPath $referenceRoot -PathType Container)) {
    throw "Reference path must be a directory: $referenceRoot"
}

$outputFullPath = [IO.Path]::GetFullPath($OutputDirectory)
if (Test-Path -LiteralPath $outputFullPath) {
    throw "Output directory already exists: $outputFullPath"
}

$references = @(
    Get-ChildItem -LiteralPath $referenceRoot -File -Recurse |
        Where-Object { $allowedExtensions -contains $_.Extension.ToLowerInvariant() } |
        Sort-Object FullName
)
if ($references.Count -eq 0) {
    throw "No supported reference images found under: $referenceRoot"
}
if ($references.Count -gt 100) {
    throw "Corpus has $($references.Count) images; maximum is 100 per run. Split it into smaller batches."
}

$benchmarkExe = Join-Path $PSScriptRoot "..\target\x86_64-pc-windows-gnu\release\vision-sr-quality.exe"
if (-not (Test-Path -LiteralPath $benchmarkExe -PathType Leaf)) {
    throw "Benchmark executable not found. Build it first with: cargo +stable-x86_64-pc-windows-gnu build --release -p vision-sr-quality --target x86_64-pc-windows-gnu"
}

New-Item -ItemType Directory -Path $outputFullPath | Out-Null
$results = [Collections.Generic.List[object]]::new()
$sampleIndex = 0
foreach ($reference in $references) {
    $sampleIndex++
    $safeBaseName = [IO.Path]::GetFileNameWithoutExtension($reference.Name) -replace "[^A-Za-z0-9._-]", "_"
    if ([string]::IsNullOrWhiteSpace($safeBaseName)) { $safeBaseName = "reference" }
    $sampleName = "{0:D3}_{1}" -f $sampleIndex, $safeBaseName
    $sampleOutput = Join-Path $outputFullPath $sampleName

    & $benchmarkExe $reference.FullName $sampleOutput $Scale $Repetitions
    if ($LASTEXITCODE -ne 0) {
        throw "Benchmark failed for '$($reference.FullName)' with exit code $LASTEXITCODE. Partial output is in '$outputFullPath'."
    }

    $report = Get-Content -LiteralPath (Join-Path $sampleOutput "report.json") -Raw | ConvertFrom-Json
    if ([int]$report.schema_version -lt 3) {
        throw "Benchmark report schema $($report.schema_version) is too old to identify CPU/GPU backends. Rebuild the release executable and rerun; partial output is in '$outputFullPath'."
    }
    foreach ($row in $report.results) {
        $results.Add([pscustomobject]@{
            reference = $reference.Name
            reference_width = $report.reference_width
            reference_height = $report.reference_height
            method = $row.method
            backend = $row.backend
            elapsed_ms_median = $row.elapsed_ms_median
            elapsed_ms_samples = @($row.elapsed_ms_samples)
            psnr_db = $row.psnr_db
            ssim_box11 = $row.ssim_box11
            output_directory = $sampleName
            output_file = $row.output_file
        })
    }
}

function Get-Median([double[]] $Values) {
    $ordered = @($Values | Sort-Object)
    if ($ordered.Count -eq 0) { return $null }
    $middle = [int][Math]::Floor($ordered.Count / 2)
    if ($ordered.Count % 2 -eq 0) {
        return ([double]$ordered[$middle - 1] + [double]$ordered[$middle]) / 2.0
    }
    return [double]$ordered[$middle]
}

$summaries = @(
    foreach ($group in ($results | Group-Object method, backend)) {
        $rows = @($group.Group)
        $timings = @($rows | ForEach-Object { [double]$_.elapsed_ms_median })
        $psnrValues = @($rows | Where-Object { $null -ne $_.psnr_db } | ForEach-Object { [double]$_.psnr_db })
        $ssimValues = @($rows | ForEach-Object { [double]$_.ssim_box11 })
        [pscustomobject]@{
            method = $rows[0].method
            backend = $rows[0].backend
            image_count = $rows.Count
            median_image_elapsed_ms = Get-Median $timings
            median_image_psnr_db = Get-Median $psnrValues
            median_image_ssim_box11 = Get-Median $ssimValues
        }
    }
)

$corpusReport = [pscustomobject]@{
    schema_version = 1
    generated_utc = [DateTime]::UtcNow.ToString("o")
    reference_directory = $referenceRoot
    reference_count = $references.Count
    scale_factor = $Scale
    repetitions_per_method = $Repetitions
    aggregation = "median of per-image median timings and per-image metrics; not a pooled pixel metric"
    metrics = "Per-image RGB PSNR and non-canonical SSIM-box11 from vision-sr-quality; inspect each child report.json for system and GPU adapter details."
    summary = $summaries
    results = @($results)
}
$corpusReport | ConvertTo-Json -Depth 8 | Set-Content -LiteralPath (Join-Path $outputFullPath "corpus-report.json") -Encoding utf8
$invariant = [Globalization.CultureInfo]::InvariantCulture
$summaryCsv = $summaries | ForEach-Object {
    [pscustomobject]@{
        method = $_.method
        backend = $_.backend
        image_count = $_.image_count
        median_image_elapsed_ms = [string]::Format($invariant, "{0:R}", [double]$_.median_image_elapsed_ms)
        median_image_psnr_db = if ($null -eq $_.median_image_psnr_db) { "" } else { [string]::Format($invariant, "{0:R}", [double]$_.median_image_psnr_db) }
        median_image_ssim_box11 = [string]::Format($invariant, "{0:R}", [double]$_.median_image_ssim_box11)
    }
}
$summaryCsv | Export-Csv -LiteralPath (Join-Path $outputFullPath "corpus-summary.csv") -Encoding utf8
$resultsCsv = $results | ForEach-Object {
    [pscustomobject]@{
        reference = $_.reference
        reference_width = $_.reference_width
        reference_height = $_.reference_height
        method = $_.method
        backend = $_.backend
        elapsed_ms_median = [string]::Format($invariant, "{0:R}", [double]$_.elapsed_ms_median)
        psnr_db = if ($null -eq $_.psnr_db) { "" } else { [string]::Format($invariant, "{0:R}", [double]$_.psnr_db) }
        ssim_box11 = [string]::Format($invariant, "{0:R}", [double]$_.ssim_box11)
        output_directory = $_.output_directory
        output_file = $_.output_file
    }
}
$resultsCsv | Export-Csv -LiteralPath (Join-Path $outputFullPath "corpus-results.csv") -Encoding utf8

Write-Output "Completed $($references.Count) reference images."
Write-Output "Corpus summary: $(Join-Path $outputFullPath 'corpus-report.json')"
