param(
    [Parameter(ValueFromRemainingArguments = $true)]
    [string[]]$CargoArguments
)
$ErrorActionPreference = 'Stop'
$taskTools = Join-Path $env:USERPROFILE '.cache\photobase-tools'
$cargoCommand = Get-Command cargo -ErrorAction SilentlyContinue
if ($cargoCommand) {
    $cargoExecutable = $cargoCommand.Source
} elseif (Test-Path -LiteralPath (Join-Path $taskTools 'cargo\bin\cargo.exe')) {
    $env:CARGO_HOME = Join-Path $taskTools 'cargo'
    $env:RUSTUP_HOME = Join-Path $taskTools 'rustup'
    $env:PATH = (Join-Path $taskTools 'cargo\bin') + ';' + $env:PATH
    $cargoExecutable = Join-Path $taskTools 'cargo\bin\cargo.exe'
} else {
    throw 'Rust is required. Install rustup with the minimal MSVC toolchain.'
}

if (-not (Get-Command cl.exe -ErrorAction SilentlyContinue)) {
    $vsDevCmd = 'C:\BuildTools\Common7\Tools\VsDevCmd.bat'
    $vswhere = Join-Path ${env:ProgramFiles(x86)} 'Microsoft Visual Studio\Installer\vswhere.exe'
    if (Test-Path -LiteralPath $vswhere) {
        $installation = & $vswhere -latest -products '*' -requires Microsoft.VisualStudio.Component.VC.Tools.x86.x64 -property installationPath
        if ($installation) { $vsDevCmd = Join-Path $installation 'Common7\Tools\VsDevCmd.bat' }
    }
    if (-not (Test-Path -LiteralPath $vsDevCmd)) {
        throw 'MSVC C++ build tools are required. Use a Visual Studio developer terminal.'
    }
    $developerEnvironment = & $env:ComSpec /d /s /c "`"`"$vsDevCmd`" -no_logo -arch=x64 >nul && set`""
    if ($LASTEXITCODE -ne 0) { throw 'Could not initialize the MSVC environment.' }
    foreach ($environmentLine in $developerEnvironment) {
        if ($environmentLine -match '^([^=]+)=(.*)$') {
            [Environment]::SetEnvironmentVariable($Matches[1], $Matches[2], 'Process')
        }
    }
}
Push-Location (Split-Path -Parent $PSScriptRoot)
try {
    & $cargoExecutable @CargoArguments
    $cargoExitCode = $LASTEXITCODE
} finally {
    Pop-Location
}
exit $cargoExitCode
