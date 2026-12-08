param([string]$Destination = 'target/release/face-assets', [string]$CrtDirectory = 'C:/BuildTools/VC/Redist/MSVC/14.44.35112/x64/Microsoft.VC143.CRT')
$ErrorActionPreference = 'Stop'
$projectDirectory = Split-Path -Parent $PSScriptRoot
$destinationDirectory = [IO.Path]::GetFullPath((Join-Path $projectDirectory $Destination))
$packageFile = Join-Path $projectDirectory '.tools/onnxruntime/runtime.nupkg'
$packageUrl = 'https://api.nuget.org/v3-flatcontainer/microsoft.ml.onnxruntime/1.30.0/microsoft.ml.onnxruntime.1.30.0.nupkg'
$packageHash = '30DF119BD9164EAA187666D93147448FDD4A9A1A3CAF83F1505DAF7AF2D1C5D2'
if (-not (Test-Path -LiteralPath $packageFile)) {
    New-Item -ItemType Directory -Force (Split-Path $packageFile) | Out-Null
    Invoke-WebRequest -Uri $packageUrl -OutFile $packageFile
}
if ((Get-FileHash -LiteralPath $packageFile -Algorithm SHA256).Hash -ne $packageHash) { throw 'ONNX Runtime package checksum mismatch' }
New-Item -ItemType Directory -Force $destinationDirectory | Out-Null
Add-Type -AssemblyName System.IO.Compression.FileSystem
$archive = [IO.Compression.ZipFile]::OpenRead($packageFile)
try {
    $files = @{
        'runtimes/win-x64/native/onnxruntime.dll' = 'onnxruntime.dll'
        'runtimes/win-x64/native/onnxruntime_providers_shared.dll' = 'onnxruntime_providers_shared.dll'
        'LICENSE' = 'LICENSE-onnxruntime.txt'
        'ThirdPartyNotices.txt' = 'ThirdPartyNotices.txt'
    }
    foreach ($entry in $files.GetEnumerator()) {
        [IO.Compression.ZipFileExtensions]::ExtractToFile($archive.GetEntry($entry.Key), (Join-Path $destinationDirectory $entry.Value), $true)
    }
} finally { $archive.Dispose() }
$modelDirectory = Join-Path $projectDirectory '.tools/face-models'
$modelManifest = Get-Content -Raw -LiteralPath (Join-Path $modelDirectory 'manifest.json') | ConvertFrom-Json
foreach ($model in $modelManifest.models) {
    $sourceFile = Join-Path $modelDirectory $model.file
    if ((Get-FileHash -LiteralPath $sourceFile -Algorithm SHA256).Hash -ne $model.sha256) { throw "Model checksum mismatch: $($model.file)" }
    Copy-Item -LiteralPath $sourceFile -Destination $destinationDirectory -Force
}
foreach ($license in @('face_detection_yunet.LICENSE','face_recognition_sface.LICENSE')) {
    Copy-Item -LiteralPath (Join-Path $modelDirectory $license) -Destination $destinationDirectory -Force
}
# App-local native dependencies: the end user needs neither Python nor a preinstalled VC runtime.
$applicationDirectory = Split-Path -Parent $destinationDirectory
foreach ($name in @('msvcp140.dll','msvcp140_1.dll','vcruntime140.dll','vcruntime140_1.dll')) {
    Copy-Item -LiteralPath (Join-Path $CrtDirectory $name) -Destination $applicationDirectory -Force
}
$licenseDocument = Join-Path $projectDirectory '.tools/onnxruntime/VC-Runtime-License.docx'
if (-not (Test-Path -LiteralPath $licenseDocument)) {
    Invoke-WebRequest -Uri 'https://visualstudio.microsoft.com/wp-content/uploads/2021/09/Visual-C-Runtime-2015-2022-License-1.docx' -OutFile $licenseDocument
}
$licenseArchive = [IO.Compression.ZipFile]::OpenRead($licenseDocument)
try {
    $reader = [IO.StreamReader]::new($licenseArchive.GetEntry('word/document.xml').Open())
    try { [xml]$licenseXml = $reader.ReadToEnd() } finally { $reader.Dispose() }
    $licenseXml.SelectNodes("//*[local-name()='p']") | ForEach-Object { $_.InnerText } | Set-Content -LiteralPath (Join-Path $applicationDirectory 'LICENSE-vc-runtime.txt') -Encoding utf8
} finally { $licenseArchive.Dispose() }
$manifest = @{runtime=@{version='1.30.0';source=$packageUrl;package_sha256=$packageHash};models=$modelManifest;files=@()}
$manifest.files = @(Get-ChildItem -LiteralPath $destinationDirectory -File | Where-Object Name -ne 'manifest.json' | ForEach-Object { @{name=$_.Name;bytes=$_.Length;sha256=(Get-FileHash -LiteralPath $_.FullName -Algorithm SHA256).Hash.ToLowerInvariant()} })
$manifest | ConvertTo-Json -Depth 8 | Set-Content -LiteralPath (Join-Path $destinationDirectory 'manifest.json') -Encoding utf8
Write-Output "Prepared independent face assets: $destinationDirectory"
