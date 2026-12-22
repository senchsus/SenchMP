$ErrorActionPreference='Stop'
$compiler=Join-Path $env:WINDIR 'Microsoft.NET\Framework64\v4.0.30319\csc.exe'
& $compiler /nologo /target:winexe /platform:x64 /codepage:65001 /r:System.Web.Extensions.dll "/out:$PSScriptRoot\SenchMP-Admin.exe" "$PSScriptRoot\Admin.cs"
if ($LASTEXITCODE) {throw 'Build failed'}
