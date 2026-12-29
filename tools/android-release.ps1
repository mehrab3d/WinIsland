# Pin the original receiver's public signing certificate. The key stays local.
param([Parameter(Mandatory)][version]$Version)
$ErrorActionPreference = 'Stop'
$certificate = '8a4495e5b899ca469624f882fc3cc84b10f5149fb93e3c50b9cac516f6e4ed97'
$oldJava = $env:JAVA_HOME
$oldSdk = $env:ANDROID_HOME
Push-Location -LiteralPath (Join-Path $PSScriptRoot '..\android')
try {
    if (!$env:JAVA_HOME) { $env:JAVA_HOME = 'C:\Program Files\Android\Android Studio\jbr' }
    if (!$env:ANDROID_HOME) { $env:ANDROID_HOME = Join-Path $env:LOCALAPPDATA 'Android\Sdk' }
    $tools = Get-ChildItem -Directory -LiteralPath (Join-Path $env:ANDROID_HOME 'build-tools') |
        Where-Object { $_.Name -match '^\d+\.\d+\.\d+$' } |
        Sort-Object { [version]$_.Name } -Descending | Select-Object -First 1
    if (!$tools) { throw 'Android SDK Build Tools are required.' }
    & .\gradlew.bat --console=plain --no-daemon testDebugUnitTest lintRelease assembleRelease
    if ($LASTEXITCODE) { throw 'Android build or tests failed.' }
    $apk = Get-Item -LiteralPath '.\app\build\outputs\apk\release\app-release.apk'
    $certs = & "$($tools.FullName)\apksigner.bat" verify --print-certs $apk.FullName
    if ($LASTEXITCODE) { throw 'APK signature verification failed.' }
    $signers = @($certs | Where-Object { $_ -match '^Signer #\d+ certificate SHA-256 digest:' })
    if ($signers.Count -ne 1 -or $signers[0] -ne "Signer #1 certificate SHA-256 digest: $certificate") {
        throw 'This APK cannot update the original receiver. Use the original signing key.'
    }
    $code = $Version.Major * 1000000 + $Version.Minor * 1000 + $Version.Build
    $info = & "$($tools.FullName)\aapt.exe" dump badging $apk.FullName
    $package = "package: name='dev.winisland.receive' versionCode='$code' versionName='$Version'"
    if ($LASTEXITCODE -or !$info[0].StartsWith($package) -or $info -contains 'application-debuggable') {
        throw 'Unexpected APK identity, version or debug configuration.'
    }
    $output = Copy-Item -LiteralPath $apk.FullName -Destination '..\WinIsland-Receiver.apk' -Force -PassThru
    $hash = (Get-FileHash -LiteralPath $output.FullName -Algorithm SHA256).Hash.ToLowerInvariant()
    Write-Output "v$Version  $hash  $($output.FullName)"
} finally {
    $env:JAVA_HOME = $oldJava
    $env:ANDROID_HOME = $oldSdk
    Pop-Location
}
