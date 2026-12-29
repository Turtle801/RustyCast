param([string]$Dir="$PSScriptRoot\..\dist")
$ErrorActionPreference='Stop'
$files=@('RustyCast-Setup.exe','RustyCast.apk','RustyCast-Linux-amd64.sh')
if(Test-Path "$Dir\RustyCast-Linux-arm64.sh"){$files+='RustyCast-Linux-arm64.sh'}
$lines=foreach($f in $files){(Get-FileHash (Join-Path $Dir $f) -Algorithm SHA256).Hash.ToLowerInvariant()+"  $f"}
[IO.File]::WriteAllText((Join-Path (Resolve-Path $Dir).Path 'SHA256SUMS'),($lines -join [char]10)+[char]10,[Text.Encoding]::ASCII)

