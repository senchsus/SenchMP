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
    $common='--server 127.0.0.1:21777 --password loopback --seconds 30'
    $driver=Start-TrioProcess driver senchmp-bot.exe "$common --name Driver --vehicle 1234 --speed 5 --drive-to 26"
    $a=Start-TrioProcess a senchmp-bot.exe "$common --name A --ride-with Driver --ride-seat 2 --ride-lag-ms 100 --vanish-at 5 --return-after 13"
    $b=Start-TrioProcess b senchmp-bot.exe "$common --name B --ride-with Driver --ride-seat 2 --loss 0.1"
    foreach($p in @($driver,$a,$b)){
        if(!$p.WaitForExit(42000) -or $p.ExitCode -ne 0){throw "client failed"}
    }
    if($server.HasExited){throw "server stopped"}
    foreach($n in 'a','b'){
        $lines=Get-Content (Join-Path $dir.FullName "$n.log") -Raw
        if($lines -notmatch 'riding in #' -or $lines -notmatch 'out of the car'){throw "failed to board or leave: $n"}
    }
    if(!(Select-String -Quiet -SimpleMatch 'both passengers bound' -Path (Join-Path $dir.FullName 'driver.log'))){throw 'seat assignment failed'}
    # A returns after the server's 10 s timeout. Require a fresh ride in the
    # second session and a separate confirmation from the driver's snapshots.
    $passenger=Get-Content (Join-Path $dir.FullName 'a.log') -Raw
    $observer=Get-Content (Join-Path $dir.FullName 'driver.log') -Raw
    if($passenger -match "can't open a new udp socket" -or
       $passenger -notmatch '(?s)joined as #\d+.*?riding in #\d+.*?vanished \(--vanish-at\).*?back \(--return-after\).*?joined as #\d+.*?riding in #\d+.*?out of the car'){
        throw 'A did not rejoin on a new socket, board again and disembark'
    }
    if($observer -notmatch '(?s)both passengers bound.*?event: Leave \{ id: \d+ \}.*?event: Join \{ id: \d+, name: "A" \}.*?both passengers bound'){
        throw 'Driver did not observe departure, return and restored distinct seats'
    }
    Write-Output 'PASS: Trio passenger timeout, reconnect and fresh seat assignment'
    Write-Output 'PASS: driver, two passengers, simultaneous seat conflict, disembark, packet loss'
} finally {
    foreach($p in $processes){if(!$p.HasExited){$p.Kill();$p.WaitForExit()}}
    Get-ChildItem $dir.FullName -File | Where-Object Extension -in '.log','.err' | ForEach-Object {Get-Content $_.FullName -Tail 18}
}

# Exercise --duo separately and measure only the server, not the bots or game.
$processes.Clear()
try {
    $duo=Start-TrioProcess duo senchmp-server.exe '--duo --bind 127.0.0.1 --port 21778 --password localduo'
    Start-Sleep -Milliseconds 800
    if($duo.HasExited){throw "Duo did not start"}
    $argsDuo='--server 127.0.0.1:21778 --password localduo --seconds 14'
    $driver=Start-TrioProcess duo-driver senchmp-bot.exe "$argsDuo --name Driver --vehicle 1234 --speed 5 --drive-to 10"
    $friend=Start-TrioProcess duo-friend senchmp-bot.exe "$argsDuo --name Friend --ride-with Driver --ride-seat 1 --ride-lag-ms 100"
    Start-Sleep -Seconds 1
    $duo.Refresh()
    $start=$duo.TotalProcessorTime.TotalSeconds
    $timer=[Diagnostics.Stopwatch]::StartNew()
    $peak=0
    for($i=0;$i -lt 44;$i++){
        Start-Sleep -Milliseconds 250
        $duo.Refresh()
        if($duo.HasExited){throw "Duo exited unexpectedly"}
        $peak=[Math]::Max([long]$peak,$duo.WorkingSet64)
    }
    $timer.Stop()
    $cpu=100*($duo.TotalProcessorTime.TotalSeconds-$start)/$timer.Elapsed.TotalSeconds
    foreach($p in @($driver,$friend)){
        if(!$p.WaitForExit(15000) -or $p.ExitCode -ne 0){throw "Duo client failed"}
    }
    $ride=Get-Content (Join-Path $dir.FullName "duo-friend.log") -Raw
    if($ride -notmatch 'riding in #' -or $ride -notmatch 'out of the car'){throw "Duo ride failed"}
    Write-Output ("DUO_METRICS duration={0:N2}s cpu_one_core={1:N3}% peak_working_set={2:N2}MiB" -f $timer.Elapsed.TotalSeconds,$cpu,($peak/1MB))
} finally {
    foreach($p in $processes){if(!$p.HasExited){$p.Kill();$p.WaitForExit()}}
    Get-Content (Join-Path $dir.FullName 'duo.log') -Tail 10
}
