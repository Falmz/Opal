# Called by typing-browser.ps1 -Sandbox. Only the test payload and Chrome
# installation are shared read-only. The guest can write to an empty log folder.
param(
    [switch]$OwnershipOnly,
    [Parameter(Mandatory)][string]$Chrome,
    [Parameter(Mandatory)][string]$TestBinary
)
$ErrorActionPreference = 'Stop'
$id = [guid]::NewGuid().ToString()
$temp = (Get-Item -LiteralPath $env:TEMP).FullName
$leaf = "OpalTypingSandbox-$id"
$app = Get-Item -LiteralPath $Chrome
if ($app.Name -ine 'chrome.exe' -or
    !((Test-Path -LiteralPath "$($app.DirectoryName)\chrome.dll") -or
      (Test-Path -LiteralPath "$($app.DirectoryName)\$($app.VersionInfo.ProductVersion)\chrome.dll"))) {
    throw 'Expected a Chrome installation directory'
}
$root = (New-Item -ItemType Directory -Path (Join-Path $temp $leaf)).FullName
$started = $false
try {
    $payload = (New-Item -ItemType Directory -Path "$root\payload").FullName
    $out = (New-Item -ItemType Directory -Path "$root\out").FullName
    Copy-Item -LiteralPath $TestBinary -Destination "$payload\test.exe"
    # A clean Sandbox may lack the Visual C++ runtime required by the MSVC test binary.
    $runtime = Join-Path $env:windir 'System32\VCRUNTIME140.dll'
    if ((Test-Path -LiteralPath $runtime) -and (Get-AuthenticodeSignature -FilePath $runtime).Status -eq 'Valid') {
        Copy-Item -LiteralPath $runtime -Destination "$payload\VCRUNTIME140.dll"
    }
    # Windows PowerShell needs a BOM for the Cyrillic fixture.
    $script = [IO.File]::ReadAllText("$PSScriptRoot\typing-browser.ps1")
    [IO.File]::WriteAllText("$payload\test.ps1", $script, [Text.UTF8Encoding]::new($true))
    $mode = if ($OwnershipOnly) { '-OwnershipOnly' } else { '' }
    @"
@echo off
powershell.exe -NoProfile -NonInteractive -ExecutionPolicy Bypass -File C:\QA\test.ps1 -TestBinary C:\QA\test.exe -Chrome C:\Chrome\chrome.exe $mode > C:\Result\test.log 2>&1
echo %errorlevel% > C:\Result\status.tmp
ren C:\Result\status.tmp status.txt
"@ | Set-Content -LiteralPath "$payload\run.cmd" -Encoding Ascii
    $config = @"
<Configuration>
  <Networking>Disable</Networking>
  <ClipboardRedirection>Disable</ClipboardRedirection>
  <MappedFolders>
    <MappedFolder><HostFolder>$([Security.SecurityElement]::Escape($payload))</HostFolder><SandboxFolder>C:\QA</SandboxFolder><ReadOnly>true</ReadOnly></MappedFolder>
    <MappedFolder><HostFolder>$([Security.SecurityElement]::Escape($app.DirectoryName))</HostFolder><SandboxFolder>C:\Chrome</SandboxFolder><ReadOnly>true</ReadOnly></MappedFolder>
    <MappedFolder><HostFolder>$([Security.SecurityElement]::Escape($out))</HostFolder><SandboxFolder>C:\Result</SandboxFolder><ReadOnly>false</ReadOnly></MappedFolder>
  </MappedFolders>
  <LogonCommand><Command>cmd.exe /d /c C:\QA\run.cmd</Command></LogonCommand>
</Configuration>
"@
    Write-Host 'Opening a dedicated Windows Sandbox window. Leave Chrome focused inside the guest.'
    wsb.exe start --id $id --config $config
    if ($LASTEXITCODE -ne 0) { throw 'Windows Sandbox failed to start' }
    $started = $true
    $connection = Start-Process wsb.exe -ArgumentList 'connect','--id',$id -WindowStyle Hidden -PassThru
    $watch = [Diagnostics.Stopwatch]::StartNew()
    while (!(Test-Path -LiteralPath "$out\status.txt")) {
        if ($connection.HasExited -and $connection.ExitCode -ne 0) { throw 'Sandbox connection failed' }
        if ($watch.Elapsed.TotalSeconds -gt 120) { throw 'Sandbox browser test timed out' }
        Start-Sleep -Milliseconds 250
    }
    Get-Content -LiteralPath "$out\test.log" -Encoding UTF8
    if ((Get-Content -LiteralPath "$out\status.txt" -Raw).Trim() -cne '0') { throw 'Sandbox browser test failed' }
} finally {
    if ($started) {
        wsb.exe stop --id $id
        if ($LASTEXITCODE -ne 0) { Write-Warning "Unable to stop Sandbox $id" }
    }
    $folder = Get-Item -LiteralPath $root
    if ($folder.Name -cne $leaf -or $folder.Parent.FullName -cne $temp -or ($folder.Attributes -band [IO.FileAttributes]::ReparsePoint)) {
        throw 'Unexpected Sandbox test directory'
    }
    Remove-Item -LiteralPath $folder.FullName -Recurse -Force
}
