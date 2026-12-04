# One-shot PowerShell connector example: pushes a styled scene & capsule badge to Islet.
$pipeName = "islet-v1"
$client = New-Object System.IO.Pipes.NamedPipeClientStream(".", $pipeName, [System.IO.Pipes.PipeDirection]::InOut)
$client.Connect(2000)

$writer = New-Object System.IO.StreamWriter($client)
$writer.AutoFlush = $true

$scene = @{
    type       = "scene"
    id         = "ps-status"
    title      = "PS"
    width      = 440
    height     = 148
    open       = "custom"
    background = "#101622"
    border     = "#38BDF855"
    nodes      = @(
        @{ type = "text"; x = 24; y = 20; w = 390; text = "PowerShell Connector"; style = "title"; color = "#F8FAFC" }
        @{ type = "text"; x = 24; y = 44; w = 390; text = "Machine: $env:COMPUTERNAME"; style = "mono"; color = "#38BDF8" }
        @{
            type = "progress"; x = 24; y = 82; w = 392; h = 8; radius = 4; value = 0.2
            fill = "#38BDF8"
            animate = @{ prop = "value"; from = 0.2; to = 1.0; duration_ms = 1200; easing = "spring" }
        }
    )
} | ConvertTo-Json -Depth 6 -Compress

$capsule = @{
    type  = "capsule"
    id    = "ps-status"
    left  = @{ icon = "gear"; color = "#38BDF8"; text = "PS" }
    right = @{ text = "READY"; color = "#5DBB63" }
} | ConvertTo-Json -Depth 4 -Compress

$writer.WriteLine($scene)
$writer.WriteLine($capsule)

$writer.Dispose()
$client.Dispose()
Write-Host "Sent scene and capsule update to Islet."
