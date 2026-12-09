param(
    [Parameter(Position = 0)]
    [string] $OutputDirectory = "",
    [switch] $Resume,
    [ValidateRange(0, 8)]
    [int] $Max429Retries = 4
)

$ErrorActionPreference = "Stop"
$datasetName = "104Vision SR research reference corpus"
if ([string]::IsNullOrWhiteSpace($OutputDirectory)) {
    if ($Resume) { throw "-Resume requires an existing output directory." }
    $stamp = [DateTime]::UtcNow.ToString("yyyyMMdd-HHmmss")
    $OutputDirectory = Join-Path "target" "sr-reference-corpus-$stamp"
}
$dataset = @(
    [pscustomobject]@{ title = "File:IMG landscape.jpg"; file = "photo-mountain-sri-lanka.jpg"; content_type = "photo"; author = "Mohamed Nusrath" },
    [pscustomobject]@{ title = "File:Image landscape.jpg"; file = "photo-village-india.jpg"; content_type = "photo"; author = "PRAVEEN PL" },
    [pscustomobject]@{ title = "File:A cleary landscape.jpg"; file = "photo-jakarta.jpg"; content_type = "photo"; author = "anindya.sasri" },
    [pscustomobject]@{ title = "File:Anime girl at beach.jpg"; file = "anime-beach-niabot.jpg"; content_type = "anime illustration"; author = "Niabot" },
    [pscustomobject]@{ title = "File:Anime1.jpg"; file = "anime-portrait-g-guytolu.jpg"; content_type = "anime illustration"; author = "G guytolu" },
    [pscustomobject]@{ title = "File:Pencil Art referenced from anime.jpg"; file = "anime-pencil-noukayami.jpg"; content_type = "anime illustration"; author = "Noukayami" }
)

$outputFullPath = [IO.Path]::GetFullPath($OutputDirectory)
$manifestPath = Join-Path $outputFullPath "manifest.json"
$manifestEntries = [Collections.Generic.List[object]]::new()
$existingEntries = @{}
$totalBytes = 0L
if (Test-Path -LiteralPath $outputFullPath) {
    if (-not $Resume) { throw "Output directory already exists; pass -Resume only for a partial corpus: $outputFullPath" }
    if (-not (Test-Path -LiteralPath $manifestPath -PathType Leaf)) { throw "Cannot resume: manifest.json is missing from $outputFullPath" }
    $priorManifest = Get-Content -LiteralPath $manifestPath -Raw | ConvertFrom-Json
    if ($priorManifest.dataset_name -ne $datasetName -or $priorManifest.status -notin @("partial", "in progress")) {
        throw "Cannot resume: the manifest is not a partial $datasetName acquisition."
    }
    foreach ($entry in @($priorManifest.references)) {
        $expected = $dataset | Where-Object { $_.file -eq $entry.file } | Select-Object -First 1
        if (-not $expected) { throw "Cannot resume: unexpected manifest file '$($entry.file)'." }
        if ($existingEntries.ContainsKey($entry.file)) { throw "Cannot resume: duplicate manifest file '$($entry.file)'." }
        $existingPath = Join-Path $outputFullPath $entry.file
        if (-not (Test-Path -LiteralPath $existingPath -PathType Leaf)) { throw "Cannot resume: manifest file '$($entry.file)' is missing." }
        $existingFile = Get-Item -LiteralPath $existingPath
        $existingHash = (Get-FileHash -LiteralPath $existingPath -Algorithm SHA256).Hash.ToLowerInvariant()
        if ($existingFile.Length -ne [long]$entry.bytes -or $existingHash -ne [string]$entry.sha256) {
            throw "Cannot resume: size or SHA-256 verification failed for '$($entry.file)'."
        }
        if ($entry.author -ne $expected.author -or $entry.content_type -ne $expected.content_type -or $entry.license -notmatch "^CC BY-SA (3|4)\.0$") {
            throw "Cannot resume: attribution or license metadata is invalid for '$($entry.file)'."
        }
        $existingEntries[$entry.file] = $entry
        $manifestEntries.Add($entry)
        $totalBytes += [long]$entry.bytes
    }
    if ($totalBytes -gt 100000000) { throw "Cannot resume: existing corpus exceeds the 100 MB total download cap." }
} else {
    if ($Resume) { throw "Cannot resume: output directory does not exist: $outputFullPath" }
    New-Item -ItemType Directory -Path $outputFullPath | Out-Null
}

$userAgent = "104VisionBenchmarkResearch/1.1 (licensed local image quality evaluation)"

function Save-CorpusManifest([string] $Status, [string] $FailureReason = "") {
    $manifest = [pscustomobject]@{
        schema_version = 1
        dataset_name = $datasetName
        purpose = "Local SR reference-image benchmarking; references are not bundled with application releases."
        status = $Status
        failure_reason = $FailureReason
        generated_utc = [DateTime]::UtcNow.ToString("o")
        total_bytes = $totalBytes
        references = @($manifestEntries)
    }
    $manifest | ConvertTo-Json -Depth 5 | Set-Content -LiteralPath $manifestPath -Encoding utf8
}

function Invoke-CommonsRequest([scriptblock] $Request) {
    for ($attempt = 0; ; $attempt++) {
        try {
            return & $Request
        } catch {
            $response = $_.Exception.Response
            $statusCode = 0
            if ($response -and $response.StatusCode) { $statusCode = [int]$response.StatusCode }
            if ($statusCode -ne 429 -and $_.Exception.Message -notmatch "\b429\b") { throw }
            if ($attempt -ge $Max429Retries) { throw "Wikimedia Commons returned HTTP 429 after $($attempt + 1) attempts. Use -Resume after the service retry window." }

            $retryAfter = $null
            if ($response -and $response.Headers) {
                try { $retryAfter = [string]$response.Headers["Retry-After"] } catch { }
                if (-not $retryAfter) {
                    try { $retryAfter = [string]$response.Headers.RetryAfter.Delta.TotalSeconds } catch { }
                }
                if (-not $retryAfter) {
                    try { $retryAfter = [string]$response.Headers.RetryAfter.Date.ToUniversalTime().Subtract([DateTime]::UtcNow).TotalSeconds } catch { }
                }
            }
            $delaySeconds = 10 * [Math]::Pow(2, $attempt)
            if ($retryAfter -match '^\d+(\.\d+)?$') { $delaySeconds = [Math]::Ceiling([double]$retryAfter) }
            elseif ($retryAfter) {
                $retryDate = [DateTimeOffset]::MinValue
                if ([DateTimeOffset]::TryParse($retryAfter, [ref]$retryDate)) {
                    $delaySeconds = [Math]::Ceiling(($retryDate - [DateTimeOffset]::UtcNow).TotalSeconds)
                }
            }
            if ($delaySeconds -gt 300) { throw "Wikimedia Commons asked the client to wait $delaySeconds seconds. Acquisition paused; use -Resume later." }
            $delaySeconds = [Math]::Max(1, [int]$delaySeconds)
            Write-Warning "Wikimedia Commons rate-limited the request; waiting $delaySeconds seconds before retry $($attempt + 1) of $Max429Retries."
            Start-Sleep -Seconds $delaySeconds
        }
    }
}

Save-CorpusManifest "in progress"
try {
    foreach ($item in $dataset) {
        if ($existingEntries.ContainsKey($item.file)) {
            Write-Output "Verified existing reference: $($item.file)"
            continue
        }

        $encodedTitle = [uri]::EscapeDataString($item.title)
        $apiUrl = "https://commons.wikimedia.org/w/api.php?action=query&titles=$encodedTitle&prop=imageinfo&iiprop=url%7Csize%7Cextmetadata&format=json"
        $api = Invoke-CommonsRequest { Invoke-RestMethod -Uri $apiUrl -Headers @{ "User-Agent" = $userAgent } -TimeoutSec 30 }
        $page = $api.query.pages.PSObject.Properties.Value | Select-Object -First 1
        if (-not $page.imageinfo -or $page.missing -ne $null) { throw "Wikimedia Commons file page was not found: $($item.title)" }
        $info = $page.imageinfo[0]
        $license = [string]$info.extmetadata.LicenseShortName.value
        $reportedAuthor = [System.Net.WebUtility]::HtmlDecode([regex]::Replace([string]$info.extmetadata.Artist.value, "<[^>]+>", "")).Trim()
        if ($license -notmatch "^CC BY-SA (3|4)\.0$") { throw "Unexpected license '$license' for $($item.title); expected CC BY-SA 3.0 or 4.0." }
        if ($reportedAuthor -notlike "*$($item.author)*") { throw "Attribution changed for $($item.title): manifest expects '$($item.author)', Commons reports '$reportedAuthor'." }
        if ([long]$info.width * [long]$info.height -gt 20000000) { throw "Reference exceeds the benchmark 20 MP limit: $($item.title) ($($info.width) x $($info.height))" }
        if ([long]$info.size -gt 25000000) { throw "Reference exceeds the 25 MB download cap: $($item.title)" }
        if ($totalBytes + [long]$info.size -gt 100000000) { throw "Corpus exceeds the 100 MB total download cap." }

        $destination = Join-Path $outputFullPath $item.file
        if (Test-Path -LiteralPath $destination) { throw "Unverified file already exists at the destination: $destination" }
        $temporaryPath = Join-Path $outputFullPath ($item.file + "." + [Guid]::NewGuid().ToString("N") + ".partial")
        try {
            Invoke-CommonsRequest { Invoke-WebRequest -Uri $info.url -OutFile $temporaryPath -Headers @{ "User-Agent" = $userAgent } -TimeoutSec 60 | Out-Null }
            $download = Get-Item -LiteralPath $temporaryPath
            if ($download.Length -ne [long]$info.size) { throw "Downloaded byte count mismatch for $($item.title). Expected $($info.size), got $($download.Length)." }
            $sha256 = (Get-FileHash -LiteralPath $temporaryPath -Algorithm SHA256).Hash.ToLowerInvariant()
            Move-Item -LiteralPath $temporaryPath -Destination $destination
        } finally {
            if (Test-Path -LiteralPath $temporaryPath) { Remove-Item -LiteralPath $temporaryPath -Force }
        }

        $licenseVersion = if ($license -match "3\.0$") { "3.0" } else { "4.0" }
        $entry = [pscustomobject]@{
            file = $item.file
            content_type = $item.content_type
            commons_title = $page.title
            source_page = "https://commons.wikimedia.org/wiki/$encodedTitle"
            author = $item.author
            license = $license
            license_url = "https://creativecommons.org/licenses/by-sa/$licenseVersion/"
            width = [int]$info.width
            height = [int]$info.height
            bytes = [long]$info.size
            sha256 = $sha256
            modifications = "None; original file downloaded for local benchmarking."
        }
        $manifestEntries.Add($entry)
        $existingEntries[$item.file] = $entry
        $totalBytes += [long]$info.size
        Save-CorpusManifest "in progress"
        Write-Output "Fetched $($item.file): $($info.width)x$($info.height), $license"
        Start-Sleep -Seconds 2
    }
} catch {
    Save-CorpusManifest "partial" $_.Exception.Message
    throw
}

Save-CorpusManifest "complete"
Write-Output "Saved $($manifestEntries.Count) licensed references and manifest to $outputFullPath"
