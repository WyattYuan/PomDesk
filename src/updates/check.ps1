$ErrorActionPreference = 'Stop'
$uri = [uri]$env:POMDESK_UPDATE_MANIFEST
if (!$uri.IsAbsoluteUri -or $uri.Scheme -ne 'https' -or !$uri.Host -or $uri.UserInfo -or $uri.Fragment) {
    exit 1
}
$handler = [Net.Http.HttpClientHandler]::new()
$handler.Proxy = [Net.WebRequest]::GetSystemWebProxy()
$handler.AllowAutoRedirect = $false
$handler.UseCookies = $false
$client = [Net.Http.HttpClient]::new($handler)
try {
    $client.Timeout = [TimeSpan]::FromSeconds(10)
    $client.MaxResponseContentBufferSize = 16KB
    $response = $client.GetAsync($uri).GetAwaiter().GetResult()
    if ([int]$response.StatusCode -ne 200) { exit 1 }
    $bytes = $response.Content.ReadAsByteArrayAsync().GetAwaiter().GetResult()
    [Console]::OpenStandardOutput().Write($bytes, 0, $bytes.Length)
} finally {
    $client.Dispose()
}
