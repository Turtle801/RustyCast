# Compile et signe l'appli Android, puis la met à disposition des téléphones associés à ce PC.
# Avant de publier, augmente versionCode (et versionName) dans app/build.gradle.kts.
$ErrorActionPreference = 'Stop'
if (-not $env:JAVA_HOME) { $env:JAVA_HOME = "$env:ProgramFiles\Android\Android Studio\jbr" }
Push-Location $PSScriptRoot
try {
    & .\gradlew.bat testDebugUnitTest assembleRelease --console=plain -q
    if ($LASTEXITCODE) { throw "La compilation a échoué : rien n'est publié." }
    $sortie = 'app\build\outputs\apk\release'
    $infos = (Get-Content "$sortie\output-metadata.json" -Raw -Encoding UTF8 | ConvertFrom-Json).elements[0]
    if ($infos.outputFile -notlike '*release.apk' -or $infos.outputFile -like '*unsigned*') { throw "L'APK n'est pas signé : la clé manque dans $HOME\.rustycast." }
    $dossier = if ($env:RUSTYCAST_DIR) { "$env:RUSTYCAST_DIR\apk" } else { "$HOME\.rustycast\apk" }
    New-Item -ItemType Directory -Force $dossier | Out-Null
    $fiche = "$dossier\version.json"
    if (Test-Path $fiche) {
        $avant = (Get-Content $fiche -Raw | ConvertFrom-Json).version_code
        if ($infos.versionCode -lt $avant) { throw "La version $($infos.versionCode) est plus ancienne que celle déjà publiée ($avant)." }
    }
    # L'APK d'abord, la fiche ensuite : un téléphone ne voit jamais une version sans son fichier.
    Copy-Item "$sortie\$($infos.outputFile)" "$dossier\RustyCast-$($infos.versionCode).apk" -Force
    $json = @{ version_code = $infos.versionCode; version_name = $infos.versionName } | ConvertTo-Json -Compress
    [IO.File]::WriteAllText("$fiche.tmp", $json)
    Move-Item "$fiche.tmp" $fiche -Force
    Write-Host "RustyCast $($infos.versionName) publié dans $dossier"
} finally { Pop-Location }
