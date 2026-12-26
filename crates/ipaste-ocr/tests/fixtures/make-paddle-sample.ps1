# Regenerates paddle-sample.png: 900x300 white background, two black text lines
# used by the ignored real-inference smoke test (tests/paddle_smoke.rs).
# Run with Windows PowerShell 5.1 from any directory:
#   powershell -NoProfile -ExecutionPolicy Bypass -File make-paddle-sample.ps1
# The file must stay UTF-8 with BOM so the Chinese literal decodes correctly.
$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName System.Drawing

$width = 900
$height = 300
$outPath = Join-Path $PSScriptRoot 'paddle-sample.png'

$bitmap = New-Object System.Drawing.Bitmap($width, $height)
$graphics = [System.Drawing.Graphics]::FromImage($bitmap)
$black = [System.Drawing.Brushes]::Black
$fontLine1 = New-Object System.Drawing.Font('Arial', 48, [System.Drawing.FontStyle]::Bold, [System.Drawing.GraphicsUnit]::Point)
$fontLine2 = New-Object System.Drawing.Font('Microsoft YaHei', 44, [System.Drawing.FontStyle]::Regular, [System.Drawing.GraphicsUnit]::Point)
try {
    $graphics.Clear([System.Drawing.Color]::White)
    $graphics.TextRenderingHint = [System.Drawing.Text.TextRenderingHint]::AntiAlias
    $graphics.DrawString('iPaste 12345', $fontLine1, $black, 30, 30)
    $graphics.DrawString('剪贴板 OCR 测试', $fontLine2, $black, 30, 160)
    $bitmap.Save($outPath, [System.Drawing.Imaging.ImageFormat]::Png)
}
finally {
    $fontLine1.Dispose()
    $fontLine2.Dispose()
    $graphics.Dispose()
}

function Get-DarkPixelCount([System.Drawing.Bitmap]$image, [int]$x, [int]$y, [int]$w, [int]$h) {
    $count = 0
    for ($row = $y; $row -lt ($y + $h) -and $row -lt $image.Height; $row++) {
        for ($col = $x; $col -lt ($x + $w) -and $col -lt $image.Width; $col++) {
            if ($image.GetPixel($col, $row).R -lt 128) { $count++ }
        }
    }
    return $count
}

$line1Dark = Get-DarkPixelCount $bitmap 30 30 840 110
$line2Dark = Get-DarkPixelCount $bitmap 30 160 840 120
$bitmap.Dispose()

Write-Output "wrote $outPath ($width x $height)"
Write-Output "dark pixels line 1 (30,30 840x110): $line1Dark"
Write-Output "dark pixels line 2 (30,160 840x120): $line2Dark"
if ($line1Dark -eq 0 -or $line2Dark -eq 0) { throw 'fixture is blank: a text line rendered no dark pixels' }
