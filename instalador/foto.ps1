# Fotografa a tela inteira. Usado nos testes do GitHub.
param([string]$Arquivo, [switch]$Conferir)
Add-Type -AssemblyName System.Windows.Forms, System.Drawing
$t = [System.Windows.Forms.Screen]::PrimaryScreen.Bounds
$b = New-Object System.Drawing.Bitmap $t.Width, $t.Height
$g = [System.Drawing.Graphics]::FromImage($b)
$g.CopyFromScreen($t.Location, [System.Drawing.Point]::Empty, $t.Size)
$b.Save((Join-Path (Get-Location) $Arquivo))

# Conta as cores do inMic na foto, para confirmar que a janela foi desenhada.
$fundo = 0; $texto = 0; $cores = @{}
for ($y = 0; $y -lt $b.Height; $y += 3) {
  for ($x = 0; $x -lt $b.Width; $x += 3) {
    $c = $b.GetPixel($x, $y)
    if ($c.R -eq 17 -and $c.G -eq 16 -and $c.B -eq 31) { $fundo++ }
    if ($c.R -eq 233 -and $c.G -eq 231 -and $c.B -eq 250) { $texto++ }
    $cores[$c.ToArgb()] = 1
  }
}
Write-Host "$Arquivo $($b.Width)x$($b.Height): fundo=$fundo texto=$texto cores=$($cores.Count)"
if ($Conferir -and ($fundo -lt 5000 -or $texto -lt 5)) { throw "A janela do inMic não foi desenhada" }
