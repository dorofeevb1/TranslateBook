# Picks a TrueRouter key out of the OpenCode auth backup by checking each one
# against GET /v1/models, then exports the working key for this session.
# Only the key length is printed, never the key itself.
$auth = Get-Content "$env:USERPROFILE\.config\opencode\auth-backup-20261126-140136.json" -Raw | ConvertFrom-Json
$candidates = $auth |
    Where-Object { $_.integrationID -eq "https://llm.trueconf.com" } |
    ForEach-Object { $_.value.key } |
    Where-Object { $_ } |
    Select-Object -Unique

$working = $null
foreach ($key in $candidates) {
    try {
        $response = Invoke-RestMethod -Uri "https://llm.trueconf.com/v1/models" `
            -Headers @{ Authorization = "Bearer $key" } -TimeoutSec 30
        if ($response.data.Count -gt 0) {
            $working = $key
            Write-Output "key length $($key.Length) works, $($response.data.Count) models"
            break
        }
    } catch {
        Write-Output "key length $($key.Length) rejected: $($_.Exception.Message)"
    }
}

if (-not $working) { throw "no working TrueRouter key in the auth backup" }
$env:BOOKTRANS_API_KEY = $working