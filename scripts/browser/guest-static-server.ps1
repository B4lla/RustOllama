# Fixed guest-only static HTTP server. No execution of workspace commands.
param([Parameter(Mandatory)][string]$Entry)
$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest
$root = 'C:\RustOllamaArtifact\payload'
$prefix = 'http://127.0.0.1:8765/'
function Test-GuestPath([string]$relative) {
    if ($relative.Length -lt 1 -or $relative.Length -gt 256) { return $false }
    foreach ($part in $relative.Split('/')) {
        if ($part -notmatch '^(?:[A-Za-z0-9]|[A-Za-z0-9][A-Za-z0-9._-]*[A-Za-z0-9])$' -or
            $part -match '^(CON|PRN|AUX|NUL|COM[1-9]|LPT[1-9])(\.|$)') { return $false }
    }
    return $true
}
if (-not (Test-GuestPath $Entry) -or [IO.Path]::GetExtension($Entry) -notin @('.html','.htm')) { throw 'Invalid guest entry.' }
$mime = @{
    '.html'='text/html; charset=utf-8'; '.htm'='text/html; charset=utf-8'
    '.css'='text/css; charset=utf-8'; '.js'='text/javascript; charset=utf-8'; '.mjs'='text/javascript; charset=utf-8'
    '.json'='application/json'; '.png'='image/png'; '.jpg'='image/jpeg'; '.jpeg'='image/jpeg'
    '.webp'='image/webp'; '.svg'='image/svg+xml'; '.txt'='text/plain; charset=utf-8'
}
# No proxy, directory listing or write access. Serve only the mapped payload.
$listener = [Net.Sockets.TcpListener]::new([Net.IPAddress]::Loopback,8765)
$listener.Start(8)
try {
    Start-Process ($prefix + $Entry)
    $clock = [Diagnostics.Stopwatch]::StartNew()
    $requests = 0
    while ($clock.Elapsed.TotalMinutes -lt 20 -and $requests -lt 2048) {
        if (-not $listener.Pending()) { Start-Sleep -Milliseconds 100; continue }
        $client = $listener.AcceptTcpClient()
        $requests++
        try {
            $client.ReceiveTimeout = 1500
            $client.SendTimeout = 1500
            $stream = $client.GetStream()
            $header = New-Object 'System.Collections.Generic.List[byte]'
            $deadline = [Diagnostics.Stopwatch]::StartNew()
            while ($header.Count -lt 8192 -and $deadline.ElapsedMilliseconds -lt 1500) {
                $b = $stream.ReadByte()
                if ($b -lt 0) { break }
                $header.Add([byte]$b)
                $n = $header.Count
                if ($n -ge 4 -and $header[$n-4] -eq 13 -and $header[$n-3] -eq 10 -and
                    $header[$n-2] -eq 13 -and $header[$n-1] -eq 10) { break }
            }
            $raw = [Text.Encoding]::ASCII.GetString($header.ToArray())
            $crlf = [string][char]13 + [char]10
            $rows = $raw -split "\r\n"
            $status = '400 Bad Request'
            $body = [byte[]]@()
            $type = 'text/plain'
            if ($raw.EndsWith($crlf+$crlf) -and $rows[0] -cmatch '^GET /([A-Za-z0-9._/-]*) HTTP/1\.[01]$') {
                $relative = $Matches[1]
                if ($relative -eq '') { $relative = $Entry }
                $hosts = @($rows | Where-Object { $_ -match '^Host:' })
                $bodyHeaders = @($rows | Where-Object { $_ -match '^(Content-Length|Transfer-Encoding):' })
                if ($hosts.Count -eq 1 -and $hosts[0] -match '^Host:\s*127\.0\.0\.1:8765\s*$' -and
                    $bodyHeaders.Count -eq 0 -and (Test-GuestPath $relative)) {
                    $ext = [IO.Path]::GetExtension($relative).ToLowerInvariant()
                    $file = Join-Path $root ($relative.Replace('/','\'))
                    $status = '404 Not Found'
                    if ($mime.ContainsKey($ext) -and [IO.File]::Exists($file)) {
                        $item = Get-Item -LiteralPath $file
                        if ($item.Length -le 2MB -and -not ($item.Attributes -band [IO.FileAttributes]::ReparsePoint)) {
                            $body = [IO.File]::ReadAllBytes($file)
                            $type = $mime[$ext]
                            $status = '200 OK'
                        }
                    }
                }
            }
            $head = @("HTTP/1.1 $status","Content-Length: $($body.Length)","Content-Type: $type",
                'Connection: close','Cache-Control: no-store','X-Content-Type-Options: nosniff',
                "Content-Security-Policy: default-src 'self'; script-src 'self' 'unsafe-inline'; style-src 'self' 'unsafe-inline'; img-src 'self' data:; connect-src 'self'; object-src 'none'; base-uri 'none'; form-action 'none'; frame-src 'none'") -join $crlf
            $bytes = [Text.Encoding]::ASCII.GetBytes($head + $crlf + $crlf)
            $stream.Write($bytes,0,$bytes.Length)
            if ($body.Length -gt 0) { $stream.Write($body,0,$body.Length) }
        } catch { } finally { $client.Dispose() }
    }
} finally { $listener.Stop() }
