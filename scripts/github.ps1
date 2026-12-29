# Publication explicite uniquement. Le dépôt doit être vide ou déjà lié au même projet.
param([Parameter(Mandatory)][string]$Repo, [string]$ReleaseDir="$PSScriptRoot\..\dist", [switch]$CreatePublic, [switch]$CheckOnly)
$ErrorActionPreference='Stop'
if($Repo -notmatch '^[A-Za-z0-9-]+/[A-Za-z0-9_.-]+$'){throw "Indique propriétaire/RustyCast."}
function Invoke-Checked([string[]]$CommandLine) {
    $exe=$CommandLine[0];$opts=$CommandLine[1..($CommandLine.Length-1)]
    & $exe @opts
    if($LASTEXITCODE){throw "Échec de $exe."}
}
$dir=(Resolve-Path $ReleaseDir).Path
$files=@('RustyCast-Setup.exe','RustyCast.apk','RustyCast-Linux-amd64.sh','SHA256SUMS')
if(Test-Path "$dir\RustyCast-Linux-arm64.sh"){$files+='RustyCast-Linux-arm64.sh'}
foreach($f in $files){if(!(Test-Path "$dir\$f")){throw "Fichier absent : $f"}}
$sums=Get-Content "$dir\SHA256SUMS"
foreach($file in $files){
    if($file -eq 'SHA256SUMS'){continue}
    $h=(Get-FileHash "$dir\$file").Hash.ToLowerInvariant()
    if($sums -notcontains "$h  $file"){throw "Empreinte invalide pour $file"}
}
Push-Location "$PSScriptRoot\.."
try{
    $version=(Get-Content pc/Cargo.toml | Select-String '^version = "([^"]+)"$' | Select-Object -First 1).Matches[0].Groups[1].Value
    $tag="v$version"
    if((git branch --show-current) -ne 'main' -or (git status --porcelain)){throw "Utilise la branche main sans modification en attente."}
    $origin=git config --get remote.origin.url
    $url="https://github.com/$Repo.git"
    if($origin -and $origin -notin @($url,"https://github.com/$Repo","git@github.com:$Repo.git")){throw "Le dépôt origin ne correspond pas."}
    if(!(git rev-parse --verify HEAD)){throw "Crée un premier commit."}
    if((git tag --list $tag) -and (git rev-list -n 1 $tag) -ne (git rev-parse HEAD)){throw "Vérifie le tag existant."}
    if($CheckOnly){Write-Host "Contrôles locaux réussis pour $tag. Aucun envoi."; return}
    Invoke-Checked @('gh','auth','status','--active')
    if($CreatePublic){Invoke-Checked @('gh','repo','create',$Repo,'--public','--description','RustyCast · Diffusion locale Windows et Android vers un écran HDMI sous Linux')}
    if(!$origin){Invoke-Checked @('git','remote','add','origin',$url)}
    Invoke-Checked @('git','push','-u','origin','main')
    if(!(git tag --list $tag)){Invoke-Checked @('git','tag',$tag)}
    if((git rev-list -n 1 $tag) -ne (git rev-parse HEAD)){throw "Le tag correspond à une autre révision."}
    Invoke-Checked @('git','push','origin',"refs/tags/$tag")
    $paths=@($files | ForEach-Object {Join-Path $dir $_})
    Invoke-Checked (@('gh','release','create',$tag,'--repo',$Repo,'--verify-tag','--draft','--title',"RustyCast $version",'--notes-file','RELEASE.md')+$paths)
}finally{Pop-Location}

