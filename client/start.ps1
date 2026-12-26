param([ValidateSet('start', 'stop', 'remove')][string]$Action = 'start')

$ErrorActionPreference = 'Stop'
$previousHost = $env:DOCKER_HOST
$previousContext = $env:DOCKER_CONTEXT
$previousImage = $env:POOL_CLIENT_IMAGE
$previousEnvFileMode = $env:COMPOSE_DISABLE_ENV_FILE
$previousEnvFiles = $env:COMPOSE_ENV_FILES
$previousRemoveOrphans = $env:COMPOSE_REMOVE_ORPHANS
Push-Location -LiteralPath $PSScriptRoot
try {
    if (-not (Get-Command docker -ErrorAction SilentlyContinue)) { throw 'Install Docker Desktop and select Linux containers.' }
    $poolEngine = @(docker context inspect --format '{{.Endpoints.docker.Host}}')
    if ($LASTEXITCODE -ne 0 -or $poolEngine.Count -ne 1) { throw 'Cannot resolve the selected Docker context.' }
    $poolEngine = $poolEngine[0]
    if ([Environment]::OSVersion.Platform -eq [PlatformID]::Win32NT) {
        if ($poolEngine -cnotmatch '\Anpipe:////\./pipe/[A-Za-z0-9_-][A-Za-z0-9_.-]*\z') {
            throw 'Select a local Docker Desktop context with a local named pipe.'
        }
    } elseif ($poolEngine -cnotmatch '\Aunix:///(?!/).+\z') {
        throw 'Select a local Docker context with a Unix socket.'
    }
    $env:DOCKER_CONTEXT = $null
    $env:DOCKER_HOST = $poolEngine
    $compose = @('--host', $poolEngine, 'compose', '-f', 'compose.yaml')
    if ($env:POOL_PEER_LAN_IP) {
        $lanIp = $null
        if (![System.Net.IPAddress]::TryParse($env:POOL_PEER_LAN_IP, [ref]$lanIp) -or
            $lanIp.AddressFamily -ne [System.Net.Sockets.AddressFamily]::InterNetwork -or
            $lanIp.ToString() -cne $env:POOL_PEER_LAN_IP) {
            throw 'Set POOL_PEER_LAN_IP to a private IPv4 address.'
        }
        $octets = $lanIp.GetAddressBytes()
        if (!($octets[0] -eq 10 -or ($octets[0] -eq 172 -and $octets[1] -ge 16 -and $octets[1] -le 31) -or
            ($octets[0] -eq 192 -and $octets[1] -eq 168))) {
            throw 'Set POOL_PEER_LAN_IP to a private IPv4 address.'
        }
        if ($env:POOL_PEER_LAN_PORT -and ($env:POOL_PEER_LAN_PORT -cnotmatch '\A[1-9][0-9]{0,4}\z' -or
            [int]$env:POOL_PEER_LAN_PORT -gt 65535)) {
            throw 'Set POOL_PEER_LAN_PORT to a valid UDP port.'
        }
        $compose += @('-f', 'compose.lan.yaml')
    }
    $compareEnvironment = (Test-Path -LiteralPath '.env') -or $env:COMPOSE_ENV_FILES
    if ($compareEnvironment) {
        $previousModel = @(docker @compose config --format json 2>$null)
        $previousOk = $LASTEXITCODE -eq 0
    }
    $env:COMPOSE_ENV_FILES = $null
    $env:COMPOSE_DISABLE_ENV_FILE = '1'
    # Both up and down can prune services defined by another Compose file.
    $env:COMPOSE_REMOVE_ORPHANS = '0'
    if ($compareEnvironment) {
        $explicitModel = @(docker @compose config --format json 2>$null)
        if (!$previousOk -or $LASTEXITCODE -ne 0 -or !$explicitModel.Count -or
            ($previousModel -join "`n") -cne ($explicitModel -join "`n")) {
            throw 'Stored Compose settings differ from the explicit environment. Set the original COMPOSE_PROJECT_NAME and required POOL_* settings to keep your existing volumes and network policy, then retry.'
        }
    }
    if ($Action -eq 'stop') {
        docker @compose stop client
        if ($LASTEXITCODE -ne 0) { throw 'Docker Compose could not stop the client.' }
        return
    }
    if ($Action -eq 'remove') {
        docker @compose down
        if ($LASTEXITCODE -ne 0) { throw 'Docker Compose could not remove the client installation.' }
        return
    }
    $platform = @(docker --host $poolEngine info --format '{{.OSType}}/{{.Architecture}}')
    if ($LASTEXITCODE -ne 0 -or $platform.Count -ne 1) {
        throw 'Cannot read the selected local Docker engine. Start Docker Desktop and try again.'
    }
    switch -Regex -CaseSensitive ($platform[0]) {
        '^linux/(amd64|x86_64)$' { $arch = 'amd64'; break }
        '^linux/(arm64|aarch64)$' { $arch = 'arm64'; break }
        '^linux/' { throw 'An amd64 or arm64 Linux container engine is required.' }
        default { throw 'Select Linux container mode in Docker Desktop and try again.' }
    }
    docker @compose version 1>$null
    if ($LASTEXITCODE -ne 0) { throw 'Install Docker Desktop with the Docker Compose v2 plugin and try again.' }
    $name = "client-linux-$arch.tar.gz"
    $images = [IO.Path]::Combine($PSScriptRoot, 'dist', 'docker')
    $archive = [IO.Path]::Combine($images, $name)
    # Release kits omit both source manifests. A checkout may retain old packaging output.
    $sourceCheckout = (Test-Path -PathType Leaf 'Dockerfile') -and (Test-Path -PathType Leaf 'Cargo.toml')
    if (!$sourceCheckout) {
        if (![IO.File]::Exists($archive)) {
            throw "Incomplete offline kit for ${arch}: missing $name. Extract the verified $arch or universal desktop ZIP."
        }
        $checksumFile = [IO.Path]::Combine($images, 'SHA256SUMS')
        if (![IO.File]::Exists($checksumFile)) {
            throw 'Incomplete offline kit: missing image checksums. Extract the verified desktop ZIP again.'
        }
        $lines = @([IO.File]::ReadAllLines($checksumFile) | Where-Object { ($_ -split '\s+')[1] -eq $name })
        if ($lines.Count -ne 1 -or ($lines[0] -split '\s+')[0] -ne (Get-FileHash -LiteralPath $archive -Algorithm SHA256).Hash) { throw 'Client image checksum mismatch.' }
        $idsFile = [IO.Path]::Combine($images, "client-linux-$arch.ids")
        if (![IO.File]::Exists($idsFile)) {
            throw 'Incomplete offline kit: missing image identities. Extract the verified desktop ZIP again.'
        }
        $expectedIds = [IO.File]::ReadAllLines($idsFile)
        function Find-KitImage {
            foreach ($id in $expectedIds) {
                if ($id -cnotmatch '\Asha256:[0-9a-f]{64}\z') { continue }
                $found = @(& {
                    # Windows PowerShell promotes redirected native stderr when an ID is absent.
                    $ErrorActionPreference = 'Continue'
                    $value = @(docker --host $poolEngine image inspect --format '{{.Id}}' $id 2>$null)
                    if ($LASTEXITCODE -eq 0) { $value }
                })
                if ($found.Count -eq 1 -and $found[0] -ceq $id) { return $id }
            }
        }
        $env:POOL_CLIENT_IMAGE = Find-KitImage
        if (!$env:POOL_CLIENT_IMAGE) {
            docker --host $poolEngine image load --input $archive
            if ($LASTEXITCODE -ne 0) { throw 'Docker could not load the client archive.' }
            $env:POOL_CLIENT_IMAGE = Find-KitImage
            if (!$env:POOL_CLIENT_IMAGE) { throw 'Docker did not expose a verified image ID for the client archive.' }
        }
    } else {
        if (!$env:POOL_CLIENT_IMAGE) { $env:POOL_CLIENT_IMAGE = 'compute-pool-client:local' }
        try { $resolved = @(docker --host $poolEngine image inspect --format '{{.Id}}' -- $env:POOL_CLIENT_IMAGE 2>$null) }
        catch { throw 'Client image is missing from this Docker engine. Load the selected image or use the offline kit.' }
        if ($LASTEXITCODE -ne 0) { throw 'Client image is missing from this Docker engine. Load the selected image or use the offline kit.' }
        if ($resolved.Count -ne 1 -or $resolved[0] -cnotmatch '\Asha256:[0-9a-f]{64}\z') {
            throw 'Docker returned an invalid client image ID.'
        }
        $env:POOL_CLIENT_IMAGE = $resolved[0]
    }
    docker @compose up -d --no-build --pull never
    if ($LASTEXITCODE -ne 0) { throw 'Docker Compose could not start the client.' }
    for ($i = 0; $i -lt 60; $i++) {
        $link = @(& {
            # Windows PowerShell can wrap redirected native stderr in an ErrorRecord.
            # A container may legitimately reject exec while Docker is starting it.
            $ErrorActionPreference = 'Continue'
            docker @compose exec -T client /usr/local/bin/compute-cli desktop-health *> $null
            if ($LASTEXITCODE -eq 2) {
                throw 'This client image does not support the desktop readiness check. Use the image and launcher from the same release.'
            }
            if ($LASTEXITCODE -ne 0) { return }
            $probe = @(docker @compose exec -T client /usr/local/bin/compute-cli desktop-url 2>$null)
            if ($LASTEXITCODE -eq 0) { $probe }
        })
        if ($link.Count -gt 0) { Write-Output $link; return }
        Start-Sleep -Seconds 1
    }
    throw 'Client startup is pending. Run docker compose -f compose.yaml logs client with your local context to inspect startup.'
} finally {
    $env:DOCKER_HOST = $previousHost
    $env:DOCKER_CONTEXT = $previousContext
    $env:POOL_CLIENT_IMAGE = $previousImage
    $env:COMPOSE_DISABLE_ENV_FILE = $previousEnvFileMode
    $env:COMPOSE_ENV_FILES = $previousEnvFiles
    $env:COMPOSE_REMOVE_ORPHANS = $previousRemoveOrphans
    Pop-Location
}
