param([Parameter(Mandatory)][string]$ClientExe)
$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest
$executable = (Resolve-Path -LiteralPath $ClientExe).Path
if ([IO.Path]::GetFileName($executable) -cne 'AyuLiteRust.exe') { throw 'Expected the staged AyuLiteRust.exe.' }
if (Get-Process -Name memreduct -ErrorAction SilentlyContinue) { throw 'MemReduct must be stopped before measuring.' }
# Match the C++ measurement's full-file preflight; these are warm-file-cache launches.
$bytes = [IO.File]::ReadAllBytes($executable)
$version = [Diagnostics.FileVersionInfo]::GetVersionInfo($executable)
if ($version.ProductName -cne 'AyuLite Rust' -or $version.FileVersion -cne '0.1.3') { throw 'Unexpected client identity or benchmark version.' }
$bytes = $null
$root = Join-Path $PSScriptRoot ('profiles\rust-' + [guid]::NewGuid().ToString('N'))
$output = Join-Path $PSScriptRoot 'rust-startup.json'
$trials = @()
for ($trial = 1; $trial -le 3; $trial++) {
    $folder = Join-Path $root $trial
    $profile = Join-Path $folder 'profile'
    foreach ($name in @('profile','roaming','local')) { [void][IO.Directory]::CreateDirectory((Join-Path $folder $name)) }
    if (@(Get-ChildItem -LiteralPath $profile -Force).Count -ne 0) { throw 'Benchmark profile is not empty.' }
    $start = [Diagnostics.ProcessStartInfo]::new($executable)
    $start.UseShellExecute = $false
    $start.WorkingDirectory = $folder
    foreach ($argument in @('--profile',$profile,'--benchmark-exit-after-ms','30000')) { $start.ArgumentList.Add($argument) }
    $start.Environment['APPDATA'] = Join-Path $folder 'roaming'
    $start.Environment['LOCALAPPDATA'] = Join-Path $folder 'local'
    $start.RedirectStandardOutput = $true
    $start.RedirectStandardError = $true
    $clock = [Diagnostics.Stopwatch]::StartNew()
    $client = [Diagnostics.Process]::Start($start)
    $stdout = $client.StandardOutput.ReadToEndAsync()
    $stderr = $client.StandardError.ReadToEndAsync()
    try {
        do {
            $client.Refresh()
            if ($client.HasExited) { throw "Exited before a responding window: $($client.ExitCode)" }
            if ($client.MainWindowHandle -ne 0 -and $client.Responding) { break }
            if ($clock.ElapsedMilliseconds -ge 15000) { throw 'No responding window within 15 seconds.' }
            Start-Sleep -Milliseconds 20
        } while ($true)
        $clock.Stop()
        $samples = @()
        $sampleClock = [Diagnostics.Stopwatch]::StartNew()
        for ($sample = 0; $sample -lt 15; $sample++) {
            if ($sample -gt 0) { Start-Sleep -Seconds 1 }
            $client.Refresh()
            if ($client.HasExited) { throw "Exited during sampling: $($client.ExitCode)" }
            $samples += [pscustomobject]@{ElapsedMs=$sampleClock.ElapsedMilliseconds;WorkingSetBytes=$client.WorkingSet64;PrivateBytes=$client.PrivateMemorySize64;CpuMs=$client.TotalProcessorTime.TotalMilliseconds}
        }
        $peakWorkingSet = $client.PeakWorkingSet64
        $startedUtc = $client.StartTime.ToUniversalTime().ToString('o')
        if (-not $client.WaitForExit(25000)) { throw "Automatic close failed; PID $($client.Id). No process was killed." }
        if ($client.ExitCode -ne 0) { throw "Client failed: $($client.ExitCode)" }
        $report = Get-Content -LiteralPath (Join-Path $profile 'benchmark.json') -Raw | ConvertFrom-Json
        if ($report.fatal -or $report.authenticated) { throw 'Unexpected fatal or authenticated benchmark state.' }
        if ($samples.Count -ne 15 -or $null -eq $report.first_ui_update_ms -or $null -eq $report.telegram_response_ms -or $report.first_ui_update_ms -lt 0) { throw 'Incomplete UI or Telegram connection evidence.' }
        $trials += [pscustomobject]@{Trial=$trial;StartedUtc=$startedUtc;FirstRespondingWindowMs=$clock.ElapsedMilliseconds;PeakWorkingSetBytes=$peakWorkingSet;App=$report;Samples=$samples}
        [pscustomobject]@{Client='AyuLite Rust';ExeSha256=(Get-FileHash -LiteralPath $executable -Algorithm SHA256).Hash.ToLowerInvariant();FileVersion=[Diagnostics.FileVersionInfo]::GetVersionInfo($executable).FileVersion;Scenario='fresh unauthenticated profile; warm EXE cache; real Telegram connection; no login or chat workload';Trials=$trials} | ConvertTo-Json -Depth 8 | Set-Content -LiteralPath $output -Encoding utf8NoBOM
        Write-Output ("Rust trial {0}: responding window {1} ms; Telegram response {2} ms" -f $trial,$clock.ElapsedMilliseconds,$report.telegram_response_ms)
    } finally {
        $client.Refresh()
        if (-not $client.HasExited -and -not $client.WaitForExit(45000)) { throw "Benchmark client did not close; PID $($client.Id). No process was killed." }
        [IO.File]::WriteAllText((Join-Path $folder 'stdout.txt'),$stdout.GetAwaiter().GetResult())
        [IO.File]::WriteAllText((Join-Path $folder 'stderr.txt'),$stderr.GetAwaiter().GetResult())
        $client.Dispose()
    }
}
Write-Output "Saved: $output"
