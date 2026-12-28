#Requires -Version 7.0
# Run from the repository root, with Google Chrome installed. Leave the fixture in
# front while it runs. The test only operates on the isolated, named test fields.
$ErrorActionPreference = 'Stop'
if (-not (Test-Path -LiteralPath 'crates\shell\src\typing\browser_test.rs')) { throw 'Run this from the Opal repository root.' }
$chrome = Join-Path $env:ProgramFiles 'Google\Chrome\Application\chrome.exe'
if (!(Test-Path -LiteralPath $chrome)) { throw 'Chrome unavailable' }
$paths = cargo test -p smooth-shell --locked --no-run --message-format json | ForEach-Object {
    $event = ConvertFrom-Json $_
    if ($event.reason -eq 'compiler-message') { Write-Host $event.message.rendered }
    if ($event.executable -and $event.profile.test) { $event.executable }
}
if ($LASTEXITCODE -ne 0 -or !$paths) { throw 'Browser integration test build failed' }
$bin = @($paths)[0]
$testRoot = (Get-Item -LiteralPath $env:TEMP).FullName
$leaf = 'OpalTypingQA-' + [guid]::NewGuid().ToString('N')
$root = (New-Item -ItemType Directory -Path (Join-Path $testRoot $leaf)).FullName
$profile = Join-Path $root 'Chrome'
$fixture = Join-Path $root 'field.html'
$old = $env:OPAL_QA_BROWSER_PID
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
let i=0; const times=[1550,1550,2600,1800,1450,520,520,520]
function advance(){step(i);if(i<times.length)setTimeout(advance,times[i++])}
function startWhenFocused(){
 if(document.hidden || !document.hasFocus()){setTimeout(startWhenFocused,80);return}
 setTimeout(advance,650)
}
startWhenFocused()
</script>
'@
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
try {
    [IO.File]::WriteAllText($fixture, $html, [Text.UTF8Encoding]::new($false))
    $argsList = @("--user-data-dir=""$profile""", "--no-first-run", "--no-default-browser-check",
        "--force-renderer-accessibility=complete", "--disable-sync", "--disable-background-networking", "--disable-extensions",
        "--window-size=520,690", "--window-position=80,80", "--app=""$([uri]::new($fixture).AbsoluteUri)""")
    $instance = Start-Process -FilePath $chrome -ArgumentList $argsList -PassThru -WindowStyle Normal
    $watch = [Diagnostics.Stopwatch]::StartNew()
    do {
        if ($instance.HasExited) { throw "Private Chrome exited ($($instance.ExitCode))" }
        Start-Sleep -Milliseconds 80
        $owner = [FixtureWindows]::Find($instance.Id, $false)
    } while ($owner -eq [IntPtr]::Zero -and $watch.Elapsed.TotalSeconds -lt 6)
    if ($owner -eq [IntPtr]::Zero) { throw 'No browser fixture window' }
    $null = [FixtureWindows]::ShowWindow($owner, 9)
    $null = [FixtureWindows]::SetForegroundWindow($owner)
    if ([FixtureWindows]::GetForegroundWindow() -ne $owner) {
        $null = (New-Object -ComObject WScript.Shell).AppActivate([int]$instance.Id)
        Start-Sleep -Milliseconds 170
    }
    if ([FixtureWindows]::GetForegroundWindow() -ne $owner) {throw 'Test window did not get focus'}
    $env:OPAL_QA_BROWSER_PID = $instance.Id
    & $bin browser_fields --ignored --nocapture --test-threads=1
    if ($LASTEXITCODE -ne 0) { throw 'Browser checks failed' }
} finally {
    $env:OPAL_QA_BROWSER_PID = $old
    if ($instance -and !$instance.HasExited) {
        $null = [FixtureWindows]::Find($instance.Id, $true)
        if (!$instance.WaitForExit(4500)) { throw "Private Chrome still open ($($instance.Id))" }
    }
    $folder = Get-Item -LiteralPath $root
    if ($folder.Name -cne $leaf -or $folder.Parent.FullName -cne $testRoot -or ($folder.Attributes -band [IO.FileAttributes]::ReparsePoint)) {
        throw 'Unexpected test directory'
    }
    Remove-Item -LiteralPath $folder.FullName -Recurse -Force
}
