param([Parameter(ValueFromRemainingArguments=$true)][string[]]$NpmArguments)
$ErrorActionPreference='Stop'
$nodeDir = Join-Path $env:LOCALAPPDATA 'Programs\Python\Python312\Lib\site-packages\playwright\driver'
if (Test-Path -LiteralPath (Join-Path $nodeDir 'node.exe')) {
    if (-not ($env:PATH -split ';' -contains $nodeDir)) {
        $env:PATH = "$nodeDir;" + $env:PATH
    }
}
$npmCommand=Get-Command npm.cmd -ErrorAction SilentlyContinue
Push-Location (Split-Path -Parent $PSScriptRoot)
try {
    if ($npmCommand) { & $npmCommand.Source @NpmArguments }
    else {
        $npmScript=Join-Path $env:USERPROFILE '.cache\photobase-tools\npm\package\bin\npm-cli.js'
        if (-not (Test-Path -LiteralPath $npmScript)) { throw 'Install Node.js with npm first.' }
        & node $npmScript @NpmArguments
    }
    $npmExitCode=$LASTEXITCODE
} finally { Pop-Location }
exit $npmExitCode
