param(
    [Parameter(Mandatory)][string]$Client,
    [Parameter(Mandatory)][string]$ApkDir,
    [string]$Out = "$PSScriptRoot\..\dist"
)
$ErrorActionPreference = 'Stop'
$root = (Resolve-Path "$PSScriptRoot\..").Path
$stage = Join-Path ([IO.Path]::GetTempPath()) ("rc-" + [guid]::NewGuid().ToString("N"))
New-Item $stage -ItemType Directory | Out-Null
New-Item $Out -ItemType Directory -Force | Out-Null
$info = Get-Content "$ApkDir\version.json" -Raw | ConvertFrom-Json
$code = [int]$info.version_code
$version = $info.version_name
if($version -notmatch '^\d+\.\d+\.\d+$' -or $code -lt 1){throw "Version non valide."}
$apk = "RustyCast-$code.apk"
Copy-Item $Client "$stage\RustyCast.exe"
Copy-Item "$ApkDir\$apk","$ApkDir\version.json","$root\pc\assets\rustycast.ico" $stage
$src = (Get-Content "$root\packaging\windows\Setup.cs" -Encoding UTF8 -Raw).Replace('@VERSION@',$version).Replace('@CODE@',"$code")
[IO.File]::WriteAllText("$stage\Setup.cs",$src,[Text.UTF8Encoding]::new($true))
Push-Location $stage
try {
    & "$env:WINDIR\Microsoft.NET\Framework64\v4.0.30319\csc.exe" /nologo /target:winexe /platform:x64 /optimize+ /win32icon:rustycast.ico /out:RustyCast-Setup.exe /r:System.Windows.Forms.dll /r:System.Drawing.dll /r:Microsoft.CSharp.dll /r:System.Web.Extensions.dll /resource:RustyCast.exe,RustyCast.exe "/resource:$apk,$apk" /resource:version.json,version.json Setup.cs
    if ($LASTEXITCODE) {throw "Compilation de l’installateur impossible."}
    $check=Start-Process -FilePath "$stage\RustyCast-Setup.exe" -ArgumentList '--verify' -PassThru -Wait -WindowStyle Hidden
    if ($check.ExitCode -ne 0) {throw "Contenu intégré incorrect."}
} finally {Pop-Location}
Copy-Item "$stage\RustyCast-Setup.exe" "$Out\RustyCast-Setup.exe" -Force
Copy-Item "$stage\$apk" "$Out\RustyCast.apk" -Force
Write-Host "Installateur vérifié dans $Out"

