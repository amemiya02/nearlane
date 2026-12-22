# Opens the app and takes a picture of the screen. Fails if the app has an error or does not stay open, and tells why.
param([Parameter(Mandatory)][string]$App, [Parameter(Mandatory)][string]$Picture, [int]$Seconds = 20)
$ErrorActionPreference = 'Stop'

$errors = "$env:LOCALAPPDATA/nearlane/app-error.txt"
$start = Get-Date
$process = Start-Process $App -PassThru
Start-Sleep $Seconds

Add-Type -AssemblyName System.Windows.Forms, System.Drawing
$screen = [System.Windows.Forms.Screen]::PrimaryScreen.Bounds
$bitmap = [System.Drawing.Bitmap]::new($screen.Width, $screen.Height)
[System.Drawing.Graphics]::FromImage($bitmap).CopyFromScreen($screen.Location, [System.Drawing.Point]::Empty, $screen.Size)
$bitmap.Save([IO.Path]::GetFullPath($Picture, $pwd))

$process.Refresh()
$news = Get-Item $errors -ErrorAction Ignore | Where-Object LastWriteTime -GT $start
if ($news) { Get-Content $news }
if (-not $process.HasExited) {
    if ($news) { throw "$App has noted an error" }
    if ($process.MainWindowHandle -eq 0 -or -not $process.Responding) { throw "$App shows no window that responds" }
    return
}

# The errors of XAML itself are only in the memory of the app.
$debugger = "${env:ProgramFiles(x86)}/Windows Kits/10/Debuggers/x64/cdb.exe"
if (Test-Path $debugger) {
    $commands = New-TemporaryFile
    Set-Content $commands 'sxn eh', 'g', '.lastevent', '!analyze -v', 'q'
    $symbols = "srv*$env:TEMP/symbols*https://msdl.microsoft.com/download/symbols"
    $session = Start-Process $debugger '-y', $symbols, '-cf', $commands, $App -NoNewWindow -PassThru
    if (-not $session.WaitForExit(240000)) { $session.Kill($true) }
}
throw "$App ended with code $($process.ExitCode)"
