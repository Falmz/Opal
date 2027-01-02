# Run from the repository root. Use -Sandbox to keep focus and input inside
# Windows Sandbox. Direct mode brings the private Chrome window to the front.
# -OwnershipOnly checks the UIA tree in a hidden window without sending input.
# The guest uses Windows PowerShell 5.1 and the host's prebuilt test binary.
[CmdletBinding(DefaultParameterSetName='Build')]
param(
    [string]$Chrome = "$env:ProgramFiles\Google\Chrome\Application\chrome.exe",
    [switch]$OwnershipOnly,
    [Parameter(ParameterSetName='Build')][switch]$Sandbox,
    [Parameter(ParameterSetName='Prebuilt', Mandatory)][string]$TestBinary
)
$ErrorActionPreference = 'Stop'
if ($Sandbox -and !(Get-Command wsb.exe -ErrorAction SilentlyContinue)) { throw 'Windows Sandbox CLI (wsb.exe) unavailable' }
$chrome = (Get-Item -LiteralPath $Chrome).FullName
if ($TestBinary) {
    $bin = (Get-Item -LiteralPath $TestBinary).FullName
} else {
    if (!(Test-Path -LiteralPath 'crates\shell\src\typing\browser_test.rs')) { throw 'Run this from the Opal repository root.' }
    $paths = @(cargo test -p smooth-shell --bin Opal --locked --no-run --message-format json | ForEach-Object {
        $event = ConvertFrom-Json $_
        if ($event.reason -eq 'compiler-message') { Write-Host $event.message.rendered }
        if ($event.executable -and $event.profile.test -and $event.target.name -ceq 'Opal') { $event.executable }
    })
    if ($LASTEXITCODE -ne 0 -or $paths.Count -ne 1) { throw 'Browser integration test build failed' }
    $bin = $paths[0]
}
if ($Sandbox) {
    & "$PSScriptRoot\typing-sandbox.ps1" -Chrome $chrome -TestBinary $bin -OwnershipOnly:$OwnershipOnly
    return
}
$test = if ($OwnershipOnly) { 'typing::editor::browser_test::browser_ownership' } else { 'typing::editor::browser_test::browser_fields' }
$listed = & $bin --list --ignored --exact $test
if ($LASTEXITCODE -ne 0 -or $listed -cnotcontains "${test}: test") { throw 'Expected browser test missing' }
$testRoot = (Get-Item -LiteralPath $env:TEMP).FullName
$leaf = 'OpalTypingQA-' + [guid]::NewGuid().ToString('N')
$old = $env:OPAL_QA_BROWSER_PID
$oldWindow = $env:OPAL_QA_BROWSER_HWND
$instance = $null
$html = @'
<!doctype html><meta charset="utf-8"><title>Opal Typing QA</title><style>p{margin:0}body{background:#24212b;color:#eee;font:18px Segoe UI;padding:18px}input,textarea,div[contenteditable]{box-sizing:border-box;display:block;font:18px Segoe UI;background:#393547;color:white;margin:9px auto;width:95%;border:1px solid #9686bf;border-radius:8px;padding:8px;white-space:pre-wrap;min-height:44px}</style>Opal Typing · проверка полей ввода

<input aria-label="Opal QA input" value="првиет ">
<textarea aria-label="Opal QA textarea">Мы подошли к окном </textarea>
<div aria-label="Opal QA chat" contenteditable="true" role="textbox" aria-multiline="true"><p><span data-slate-string="true">Я уверен что&nbsp;</span></p></div>
<div aria-label="Opal QA rich" contenteditable="true">Она пришёл&nbsp;</div>
<input aria-label="Opal QA hint" value="hel">
<input aria-label="Opal QA password" type="password" value="fixture">
<input aria-label="Opal QA readonly" readonly value="fixture">
<input aria-label="Opal QA selected" value="fixture">
<input aria-label="Opal QA end" value="">
<script>
const nodes=[...document.querySelectorAll('input,textarea,div[contenteditable]')];
function step(i){
let el=nodes[i]; if(!el)return; el.focus();if(el.setSelectionRange)el.setSelectionRange(i==7?0:el.value.length,el.value.length);else{let r=document.createRange();r.selectNodeContents(el);r.collapse(false);getSelection().removeAllRanges();getSelection().addRange(r)}document.title="Opal Typing QA "+i;
}
// Allow the hint test to accept, read back and undo before focus moves on.
let i=0; const times=[1550,1550,2600,1800,2650,520,520,520]
function advance(){step(i);if(i<times.length)setTimeout(advance,times[i++])}
function startWhenFocused(){
 if(document.hidden || !document.hasFocus()){setTimeout(startWhenFocused,80);return}
 setTimeout(advance,650)
}
startWhenFocused()
</script>
'@
if (!('FixtureWindows' -as [type])) {
Add-Type -TypeDefinition @'
using System;
using System.Text;
using System.Runtime.InteropServices;
public class FixtureWindows {
public delegate bool Check(IntPtr h,IntPtr data);
[DllImport("user32.dll")] public static extern bool EnumWindows(Check f,IntPtr data);
[DllImport("user32.dll")] public static extern int GetWindowThreadProcessId(IntPtr h, out uint id);
[DllImport("user32.dll",CharSet=CharSet.Unicode)] public static extern int GetClassName(IntPtr h,StringBuilder name,int len);
[DllImport("user32.dll",CharSet=CharSet.Unicode)] public static extern int GetWindowText(IntPtr h,StringBuilder name,int len);
[DllImport("user32.dll")] public static extern bool IsWindowVisible(IntPtr hwnd);
[DllImport("user32.dll")] public static extern bool PostMessage(IntPtr hwnd, uint msg,IntPtr w,IntPtr l);
[DllImport("user32.dll")] public static extern bool ShowWindow(IntPtr hwnd, int how);
[DllImport("user32.dll")] public static extern bool SetForegroundWindow(IntPtr hwnd);
[DllImport("user32.dll")] public static extern IntPtr GetForegroundWindow();
public static IntPtr Find(int pid,bool close) {
IntPtr first=IntPtr.Zero;
EnumWindows(delegate(IntPtr h,IntPtr data){
uint p;GetWindowThreadProcessId(h,out p); if(p!=pid)return true;
var cl=new StringBuilder(160); GetClassName(h,cl,160);
if(cl.ToString()=="Chrome_WidgetWin_1"){var title=new StringBuilder(160);GetWindowText(h,title,160);
if(title.ToString().StartsWith("Opal Typing QA")){Console.WriteLine("Opal QA: "+h+" "+title+" "+IsWindowVisible(h));first=h;if(close)PostMessage(h,0x10,IntPtr.Zero,IntPtr.Zero);}}
return true;},IntPtr.Zero);return first;
}
}
'@
}
$root = (New-Item -ItemType Directory -Path (Join-Path $testRoot $leaf)).FullName
try {
    $profile = Join-Path $root 'Chrome'
    $fixture = Join-Path $root 'field.html'
    if ($OwnershipOnly) { $html = $html.Substring(0, $html.IndexOf('<script>')) }
    [IO.File]::WriteAllText($fixture, $html, [Text.UTF8Encoding]::new($false))
    $argsList = @("--user-data-dir=""$profile""", "--no-first-run", "--no-default-browser-check",
        "--force-renderer-accessibility=complete", "--disable-sync", "--disable-background-networking", "--disable-extensions",
        "--window-size=520,690", "--window-position=80,80", "--app=""$([uri]::new($fixture).AbsoluteUri)""")
    if ($OwnershipOnly) {
        $argsList += @('--disable-features=CalculateNativeWinOcclusion', '--disable-backgrounding-occluded-windows', '--disable-renderer-backgrounding', '--disable-gpu')
    }
    $style = if ($OwnershipOnly) { 'Hidden' } else { 'Normal' }
    $instance = Start-Process -FilePath $chrome -ArgumentList $argsList -PassThru -WindowStyle $style
    $watch = [Diagnostics.Stopwatch]::StartNew()
    do {
        if ($instance.HasExited) { throw "Private Chrome exited ($($instance.ExitCode))" }
        Start-Sleep -Milliseconds 80
        $owner = [FixtureWindows]::Find($instance.Id, $false)
    } while ($owner -eq [IntPtr]::Zero -and $watch.Elapsed.TotalSeconds -lt 6)
    if ($owner -eq [IntPtr]::Zero) { throw 'No browser fixture window' }
    if (!$OwnershipOnly) {
        $null = [FixtureWindows]::ShowWindow($owner, 9)
        $null = [FixtureWindows]::SetForegroundWindow($owner)
        if ([FixtureWindows]::GetForegroundWindow() -ne $owner) {
            $null = (New-Object -ComObject WScript.Shell).AppActivate([int]$instance.Id)
            Start-Sleep -Milliseconds 170
        }
        if ([FixtureWindows]::GetForegroundWindow() -ne $owner) {throw 'Test window did not get focus'}
    }
    $env:OPAL_QA_BROWSER_HWND = $owner.ToInt64()
    $env:OPAL_QA_BROWSER_PID = $instance.Id
    & $bin --exact $test --ignored --nocapture --test-threads=1
    if ($LASTEXITCODE -ne 0) { throw 'Browser checks failed' }
} finally {
    $env:OPAL_QA_BROWSER_PID = $old
    $env:OPAL_QA_BROWSER_HWND = $oldWindow
    if ($instance -and !$instance.HasExited) {
        $null = [FixtureWindows]::Find($instance.Id, $true)
        if (!$instance.WaitForExit(4500)) {
            # A startup failure can leave Chrome without a named fixture to close.
            # Only terminate the process we started with the new profile.
            $instance.Kill()
            if (!$instance.WaitForExit(4500)) { throw "Private Chrome still open ($($instance.Id))" }
        }
    }
    $folder = Get-Item -LiteralPath $root
    if ($folder.Name -cne $leaf -or $folder.Parent.FullName -cne $testRoot -or ($folder.Attributes -band [IO.FileAttributes]::ReparsePoint)) {
        throw 'Unexpected test directory'
    }
    Remove-Item -LiteralPath $folder.FullName -Recurse -Force
}
