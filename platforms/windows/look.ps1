# Opens the app and takes a picture of the screen. Fails if the app has an error or does not stay open, and tells why.
param(
    [Parameter(Mandatory)][string]$App,
    [Parameter(Mandatory)][string]$Picture,
    [int]$Seconds = 20,
    # Another user, whose environment has to be set already.
    [pscredential]$As
)
$ErrorActionPreference = 'Stop'

function Debug([string[]]$Target, [string[]]$Commands) {
    $debugger = "${env:ProgramFiles(x86)}/Windows Kits/10/Debuggers/x64/cdb.exe"
    if (-not (Test-Path $debugger)) { return }
    Set-Content debugger.txt $Commands
    $symbols = "srv*$pwd/symbols*https://msdl.microsoft.com/download/symbols"
    $session = Start-Process $debugger (@('-y', $symbols, '-cf', 'debugger.txt') + $Target) -NoNewWindow -PassThru
    if (-not $session.WaitForExit(240000)) { $session.Kill($true) }
}

$errors = "$env:LOCALAPPDATA/nearlane/app-error.txt"
$start = Get-Date
$user = if ($As) { @{ Credential = $As; LoadUserProfile = $true; WorkingDirectory = Split-Path $App } } else { @{} }
$process = Start-Process $App -PassThru @user
Start-Sleep $Seconds

Add-Type -AssemblyName System.Windows.Forms, System.Drawing
$screen = [System.Windows.Forms.Screen]::PrimaryScreen.Bounds
$bitmap = [System.Drawing.Bitmap]::new($screen.Width, $screen.Height)
[System.Drawing.Graphics]::FromImage($bitmap).CopyFromScreen($screen.Location, [System.Drawing.Point]::Empty, $screen.Size)
$bitmap.Save([IO.Path]::GetFullPath($Picture, $pwd))

$news = Get-Item $errors -ErrorAction Ignore | Where-Object LastWriteTime -GT $start
if ($news) { Get-Content $news }
if ($process.HasExited) {
    # The errors of XAML itself are only in the memory of the app.
    Debug $App 'sxn eh', 'g', '.lastevent', '!analyze -v', 'q'
    throw "$App ended with code $($process.ExitCode)"
}
if ($news) { throw "$App has noted an error" }
$now = Get-Process -Id $process.Id
if ($now.MainWindowHandle -eq 0 -or -not $now.Responding) {
    # What it does instead.
    Debug '-pv', '-p', $process.Id '~0 k 60', 'qd'
    throw "$App shows no window that responds"
}
