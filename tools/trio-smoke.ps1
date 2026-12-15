# CI only: all processes use loopback and a disposable runner directory.
$ErrorActionPreference = 'Stop'
$root = (Resolve-Path 'target/release').Path
$dir = New-Item -ItemType Directory -Path (Join-Path $env:RUNNER_TEMP ([guid]::NewGuid().ToString()))
$processes = [Collections.Generic.List[Diagnostics.Process]]::new()
function Start-TrioProcess($name,$file,$options) {
    $proc = Start-Process -FilePath (Join-Path $root $file) -WorkingDirectory $dir.FullName -WindowStyle Hidden -PassThru -ArgumentList $options -RedirectStandardOutput (Join-Path $dir.FullName "$name.log") -RedirectStandardError (Join-Path $dir.FullName "$name.err")
    $processes.Add($proc)
    return $proc
}
try {
    $server=Start-TrioProcess server senchmp-server.exe '--trio --bind 127.0.0.1 --port 21777 --password loopback'
    Start-Sleep -Milliseconds 800
    $common='--server 127.0.0.1:21777 --password loopback --seconds 10'
    $driver=Start-TrioProcess driver senchmp-bot.exe "$common --name Driver --vehicle 1234 --speed 5 --drive-to 7"
    $a=Start-TrioProcess a senchmp-bot.exe "$common --name A --ride-with Driver --ride-seat 2 --ride-lag-ms 100"
    $b=Start-TrioProcess b senchmp-bot.exe "$common --name B --ride-with Driver --ride-seat 2 --loss 0.1"
    foreach($p in @($driver,$a,$b)){
        if(!$p.WaitForExit(20000) -or $p.ExitCode -ne 0){throw "client failed"}
    }
    if($server.HasExited){throw "server stopped"}
    foreach($n in 'a','b'){
        $lines=Get-Content (Join-Path $dir.FullName "$n.log") -Raw
        if($lines -notmatch 'riding in #' -or $lines -notmatch 'out of the car'){throw "failed to board or leave: $n"}
    }
    if(!(Select-String -Quiet -SimpleMatch 'both passengers bound' -Path (Join-Path $dir.FullName 'driver.log'))){throw 'seat assignment failed'}
    Write-Output 'PASS: driver, two passengers, simultaneous seat conflict, disembark, packet loss'
} finally {
    foreach($p in $processes){if(!$p.HasExited){$p.Kill();$p.WaitForExit()}}
    Get-ChildItem $dir.FullName -File | Where-Object Extension -in '.log','.err' | ForEach-Object {Get-Content $_.FullName -Tail 18}
}
