# Exercise the actual PowerShell launcher without requiring a daemon.
$ErrorActionPreference = 'Stop'
$dir = Join-Path ([IO.Path]::GetTempPath()) ("Compute Pool [beta] " + [guid]::NewGuid())
$callerDirectory = (Get-Location).Path
$state = @{
    Endpoint = ''
    ImageMissing = $false
    Platform = 'linux/amd64'
    ProbeFailures = 0
    Calls = [Collections.Generic.List[string]]::new()
    HostBefore = $env:DOCKER_HOST
    ContextBefore = $env:DOCKER_CONTEXT
    ImageBefore = $env:POOL_CLIENT_IMAGE
    LanIpBefore = $env:POOL_PEER_LAN_IP
    LanPortBefore = $env:POOL_PEER_LAN_PORT
    ComposeFileBefore = $env:COMPOSE_FILE
    EnvFilesBefore = $env:COMPOSE_ENV_FILES
    DisableEnvFileBefore = $env:COMPOSE_DISABLE_ENV_FILE
    RemoveOrphansBefore = $env:COMPOSE_REMOVE_ORPHANS
    StoredModel = '{"name":"client-fixture"}'
    ExplicitModel = '{"name":"client-fixture"}'
    LifecycleExit = 0
}
function docker {
    $global:LASTEXITCODE = 0
    $state.Calls.Add(($args -join ' '))
    if ($args[0] -eq 'context') { return $state.Endpoint }
    if ($args[0] -ne '--host' -or $args[1] -cne $state.Endpoint -or
        $env:DOCKER_CONTEXT -or $env:DOCKER_HOST -cne $state.Endpoint) {
        throw 'Docker command escaped the selected local endpoint.'
    }
    if ($args -contains '{{.OSType}}/{{.Architecture}}') {
        if (!$state.Platform) { $global:LASTEXITCODE = 1; return }
        return $state.Platform
    }
    if ($args -contains 'image' -and $args -contains 'inspect' -and $state.ImageMissing) {
        $global:LASTEXITCODE = 1
        return
    }
    if ($args -contains 'image' -and $args -contains 'load') { $state.KitLoaded = $true; return }
    if ($args -contains 'config') {
        if ($env:COMPOSE_ENV_FILES) { return $state.StoredModel }
        return $state.ExplicitModel
    }
    if ($args -contains 'stop' -or $args -contains 'down') {
        if ((Get-Location).Path -ne (Get-Item -LiteralPath $dir).FullName -or
            $env:COMPOSE_ENV_FILES -or $env:COMPOSE_DISABLE_ENV_FILE -cne '1' -or
            (($args -contains 'down') -and $env:COMPOSE_REMOVE_ORPHANS -cne '0')) {
            throw 'Lifecycle action used the wrong directory or Compose environment.'
        }
        $global:LASTEXITCODE = $state.LifecycleExit
        return
    }
    if ($args -contains '{{.Id}}' -and $args[-1] -like 'sha256:*' -and !$state.KitLoaded) {
        $global:LASTEXITCODE = 1
        return
    }
    if ($args -contains 'up') {
        if ($env:COMPOSE_REMOVE_ORPHANS -cne '0') { throw 'Startup enabled automatic removal of other services.' }
        $state.StartedImage = $env:POOL_CLIENT_IMAGE
        $state.StartedIn = (Get-Location).Path
    }
    if ($args -contains '{{.Id}}' -and ($args[-1] -eq $state.ImageId -or $args[-1] -eq 'compute-pool-client:preloaded')) {
        return $state.ImageId
    }
    if ($args -contains 'desktop-health') {
        if ($state.ProbeFailures -gt 0) {
            $state.ProbeFailures--
            if ([Environment]::OSVersion.Platform -eq [PlatformID]::Win32NT) {
                & "$env:SystemRoot/System32/cmd.exe" /d /c 'echo fixture starting 1>&2 & exit /b 1'
            } else {
                & /bin/sh -c 'echo fixture starting >&2; exit 1'
            }
            $global:LASTEXITCODE = $LASTEXITCODE
            return
        }
        return
    }
    if ($args -contains 'desktop-url') { return 'fixture-session' }
}
try {
    $env:POOL_PEER_LAN_IP = $null
    $env:POOL_PEER_LAN_PORT = $null
    $env:COMPOSE_ENV_FILES = $null
    [void][IO.Directory]::CreateDirectory($dir)
    [IO.File]::Copy((Join-Path $PSScriptRoot '../start.ps1'), (Join-Path $dir 'start.ps1'))
    $images = Join-Path $dir 'dist/docker'
    [void][IO.Directory]::CreateDirectory($images)
    $name = 'client-linux-amd64.tar.gz'
    $image = Join-Path $images $name
    [IO.File]::WriteAllBytes($image, [byte[]](1,2,3))
    $state.ImageId = 'sha256:' + ('1' * 64)
    $ids = Join-Path $images 'client-linux-amd64.ids'
    [IO.File]::WriteAllText($ids, $state.ImageId + "`n" + 'sha256:' + ('2' * 64) + "`n")
    $sum = (Get-FileHash -LiteralPath $image -Algorithm SHA256).Hash
    [IO.File]::WriteAllText((Join-Path $images 'SHA256SUMS'), "$sum  $name`n")
    $windowsHost = [Environment]::OSVersion.Platform -eq [PlatformID]::Win32NT
    $denied = @('ssh://example.invalid', 'tcp://127.0.0.1:2375',
                'npipe:////example.invalid/pipe/docker_engine', 'unix:////example.invalid/share', '')
    if ($windowsHost) { $denied += 'unix:///var/run/docker.sock' }
    foreach ($endpoint in $denied) {
        $state.Endpoint = $endpoint
        foreach ($action in 'start', 'stop', 'remove') {
            $state.Calls.Clear()
            $errorText = ''
            try { & (Join-Path $dir 'start.ps1') -Action $action | Out-Null } catch { $errorText = $_.Exception.Message }
            if ($errorText -notmatch 'context' -or $state.Calls.Count -ne 1 -or
                $state.Calls[0] -notlike 'context inspect *') { throw "Remote context guard failed for $action." }
        }
    }
    $state.Endpoint = if ($windowsHost) { 'npipe:////./pipe/dockerDesktopLinuxEngine' } else { 'unix:///tmp/local pool/docker.sock' }
    foreach ($case in @(
        @{ Platform = ''; Message = 'Cannot read the selected local Docker engine' },
        @{ Platform = 'windows/x86_64'; Message = 'Select Linux container mode' },
        @{ Platform = 'linux/riscv64'; Message = 'amd64 or arm64 Linux container engine' }
    )) {
        $state.Platform = $case.Platform
        $state.Calls.Clear()
        $errorText = ''
        try { & (Join-Path $dir 'start.ps1') | Out-Null } catch { $errorText = $_.Exception.Message }
        if ($errorText -notmatch $case.Message -or $state.Calls.Count -ne 2) { throw 'Engine diagnosis failed.' }
    }
    $state.Platform = 'linux/x86_64'
    $state.ProbeFailures = 1
    $state.Calls.Clear()
    $env:DOCKER_CONTEXT = 'test-context-before-launch'
    $env:DOCKER_HOST = 'tcp://old.example.invalid:2376'
    $env:POOL_CLIENT_IMAGE = 'previous-image'
    $env:COMPOSE_REMOVE_ORPHANS = '1'
    $link = & (Join-Path $dir 'start.ps1')
    if (@($state.Calls | Where-Object { $_ -like '* image load --input *' }).Count -ne 1) {
        throw 'First install did not load the bundled image once.'
    }
    if ($link -ne 'fixture-session' -or
        $state.Calls -notcontains "--host $($state.Endpoint) compose -f compose.yaml up -d --no-build --pull never" -or
        $env:DOCKER_CONTEXT -cne 'test-context-before-launch' -or $env:DOCKER_HOST -cne 'tcp://old.example.invalid:2376' -or
        $env:POOL_CLIENT_IMAGE -cne 'previous-image' -or $env:COMPOSE_REMOVE_ORPHANS -cne '1' -or
        @($state.Calls | Where-Object { $_ -like '* desktop-health' }).Count -ne 2 -or
        @($state.Calls | Where-Object { $_ -like '* desktop-url' }).Count -ne 1) { throw 'Pinned startup, readiness retry or environment restoration failed.' }
    if ($state.StartedIn -ne (Get-Item -LiteralPath $dir).FullName -or (Get-Location).Path -ne $callerDirectory) {
        throw 'The launcher must start Compose in the literal kit directory and restore the caller directory.'
    }
    Write-Output 'Passed literal kit directory, local engine selection, mode diagnosis, warm-up retry and environment restoration.'
    $state.Calls.Clear()
    $link = & (Join-Path $dir 'start.ps1')
    if ($link -ne 'fixture-session' -or $state.StartedImage -cne $state.ImageId -or $state.Calls -match 'image load') {
        throw 'Reopening the kit must reuse its exact installed image ID.'
    }
    $state.ImageMissing = $true
    $state.Calls.Clear()
    try { & (Join-Path $dir 'start.ps1'); throw 'Unresolved kit image accepted.' }
    catch { if ($_ -notmatch 'verified image ID') { throw } }
    if (!($state.Calls -match 'image load') -or $state.Calls -match ' up |compute-pool-client:local') {
        throw 'An unresolved kit image must stop before Compose startup.'
    }
    $state.ImageMissing = $false
    Remove-Item -LiteralPath $ids
    $state.Calls.Clear()
    try { & (Join-Path $dir 'start.ps1'); throw 'Incomplete kit accepted.' }
    catch { if ($_ -notmatch 'missing image identities') { throw } }
    if ($state.Calls -match 'image load| up ') { throw 'Incomplete kit reached image startup.' }
    # Teardown still works after the source archive is gone.
    Remove-Item -LiteralPath $image
    $env:COMPOSE_FILE = 'other-project.yaml'
    $env:COMPOSE_ENV_FILES = 'previous.env'
    $env:COMPOSE_DISABLE_ENV_FILE = '0'
    $env:COMPOSE_REMOVE_ORPHANS = '1'
    foreach ($action in 'stop', 'remove') {
        $composePrefix = "--host $($state.Endpoint) compose -f compose.yaml"
        if ($action -eq 'remove') {
            $env:POOL_PEER_LAN_IP = '10.2.3.4'
            $composePrefix += ' -f compose.lan.yaml'
        }
        $expected = if ($action -eq 'stop') { "$composePrefix stop client" } else { "$composePrefix down" }
        foreach ($exitCode in 0, 1) {
            $state.LifecycleExit = $exitCode
            $state.Calls.Clear()
            $errorText = ''
            try { & (Join-Path $dir 'start.ps1') -Action $action | Out-Null } catch { $errorText = $_.Exception.Message }
            if (($exitCode -eq 0 -and $errorText) -or ($exitCode -ne 0 -and $errorText -notmatch "could not $action")) {
                throw "Unexpected lifecycle outcome for $action with Docker exit $exitCode."
            }
            if ($state.Calls.Count -ne 4 -or $state.Calls[0] -notlike 'context inspect *' -or
                $state.Calls[1] -cne "$composePrefix config --format json" -or
                $state.Calls[2] -cne "$composePrefix config --format json" -or $state.Calls[3] -cne $expected) {
                throw "Unexpected Compose command for $action."
            }
            if ((Get-Location).Path -ne $callerDirectory -or $env:COMPOSE_ENV_FILES -cne 'previous.env' -or
                $env:COMPOSE_DISABLE_ENV_FILE -cne '0' -or $env:COMPOSE_REMOVE_ORPHANS -cne '1' -or
                $env:DOCKER_CONTEXT -cne 'test-context-before-launch' -or $env:DOCKER_HOST -cne 'tcp://old.example.invalid:2376' -or
                $env:POOL_CLIENT_IMAGE -cne 'previous-image' -or $env:COMPOSE_FILE -cne 'other-project.yaml') {
                throw "$action did not restore the caller's directory and environment."
            }
        }
    }
    $state.StoredModel = '{"name":"different-project"}'
    $state.Calls.Clear()
    try { & (Join-Path $dir 'start.ps1') -Action remove; throw 'Ambiguous project removal accepted.' }
    catch { if ($_ -notmatch 'Stored Compose settings differ') { throw } }
    if ($state.Calls.Count -ne 3 -or $state.Calls -match ' down$') { throw 'Removal ran despite a project mismatch.' }
    $env:COMPOSE_ENV_FILES = $null
    Write-Output 'Passed pinned stop and remove with missing archive, legacy project checks, retained volumes and cleanup on failure.'
    [IO.File]::WriteAllBytes($image, [byte[]](1,2,3))
    [IO.File]::WriteAllText((Join-Path $dir 'Cargo.toml'), '')
    [IO.File]::WriteAllText((Join-Path $dir 'Dockerfile'), '')
    $env:POOL_CLIENT_IMAGE = 'compute-pool-client:preloaded'
    $env:POOL_PEER_LAN_IP = '192.168.20.1'
    $env:POOL_PEER_LAN_PORT = '49152'
    $state.Calls.Clear()
    $link = & (Join-Path $dir 'start.ps1')
    # PowerShell consumes -- for a function mock. Native executables receive it.
    if ($link -ne 'fixture-session' -or
        $state.StartedImage -cne $state.ImageId -or
        $state.Calls -match 'image load' -or
        $state.Calls -notcontains "--host $($state.Endpoint) image inspect --format {{.Id}} compute-pool-client:preloaded" -or
        $state.Calls -notcontains "--host $($state.Endpoint) compose -f compose.yaml -f compose.lan.yaml up -d --no-build --pull never") {
        throw 'Preloaded LAN fixture started with unexpected Docker arguments.'
    }

    $state.ImageId = 'sha256:short'
    $state.Calls.Clear()
    try { & (Join-Path $dir 'start.ps1'); throw 'Malformed image ID accepted.' }
    catch { if ($_ -notmatch 'invalid client image ID') { throw } }
    if ($state.Calls -match ' up ') { throw 'Malformed image ID reached Compose startup.' }

    $state.ImageMissing = $true
    $state.Calls.Clear()
    try { & (Join-Path $dir 'start.ps1'); throw 'Missing preloaded image accepted.' }
    catch { if ($_ -notmatch 'Client image is missing') { throw } }
    if ($state.Calls -match ' up ') { throw 'Missing image reached Compose startup.' }

    $env:POOL_PEER_LAN_IP = '0.0.0.0'
    $state.Calls.Clear()
    try { & (Join-Path $dir 'start.ps1'); throw 'Wildcard peer bind accepted.' }
    catch { if ($_ -notmatch 'private IPv4') { throw } }
    if ($state.Calls.Count -ne 1) { throw 'Invalid LAN address escaped context inspection.' }
    Write-Output 'Passed preloaded image pinning and private LAN checks.'
} finally {
    $env:DOCKER_CONTEXT = $state.ContextBefore
    $env:DOCKER_HOST = $state.HostBefore
    $env:POOL_CLIENT_IMAGE = $state.ImageBefore
    $env:POOL_PEER_LAN_IP = $state.LanIpBefore
    $env:POOL_PEER_LAN_PORT = $state.LanPortBefore
    $env:COMPOSE_FILE = $state.ComposeFileBefore
    $env:COMPOSE_ENV_FILES = $state.EnvFilesBefore
    $env:COMPOSE_DISABLE_ENV_FILE = $state.DisableEnvFileBefore
    $env:COMPOSE_REMOVE_ORPHANS = $state.RemoveOrphansBefore
    if (Test-Path -LiteralPath $dir) { Remove-Item -LiteralPath $dir -Recurse -Force }
}
