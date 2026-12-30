# Fotografa a tela inteira. Usado nos testes do GitHub.
param([string]$Arquivo)
Add-Type -AssemblyName System.Windows.Forms, System.Drawing
$t = [System.Windows.Forms.Screen]::PrimaryScreen.Bounds
$b = New-Object System.Drawing.Bitmap $t.Width, $t.Height
$g = [System.Drawing.Graphics]::FromImage($b)
$g.CopyFromScreen($t.Location, [System.Drawing.Point]::Empty, $t.Size)
$b.Save((Join-Path (Get-Location) $Arquivo))
