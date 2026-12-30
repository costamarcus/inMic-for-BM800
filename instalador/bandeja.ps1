# Confere o ícone do programa e se, minimizada, a janela sai da barra de tarefas
# e volta quando o inMic é aberto de novo. Usado nos testes do GitHub.
param($Processo, [string]$Programa)
Add-Type -AssemblyName System.Drawing
Add-Type -Namespace Win -Name Janela -MemberDefinition @"
[DllImport("user32.dll")] public static extern bool ShowWindowAsync(IntPtr w, int como);
[DllImport("user32.dll")] public static extern bool IsWindowVisible(IntPtr w);
[DllImport("user32.dll")] public static extern bool IsIconic(IntPtr w);
"@

$icone = [System.Drawing.Icon]::ExtractAssociatedIcon($Programa).ToBitmap()
$roxos = 0
for ($y = 0; $y -lt $icone.Height; $y++) {
  for ($x = 0; $x -lt $icone.Width; $x++) {
    $c = $icone.GetPixel($x, $y)
    if ($c.A -gt 200 -and $c.B -gt 200 -and $c.R -gt 100 -and $c.G -lt 180) { $roxos++ }
  }
}
Write-Host "Ícone $($icone.Width)x$($icone.Height), pontos roxos: $roxos"
if ($roxos -lt 20) { throw "O programa está sem o ícone do inMic" }

$w = $Processo.MainWindowHandle
[Win.Janela]::ShowWindowAsync($w, 6) | Out-Null # minimizar
Start-Sleep 3
if ([Win.Janela]::IsWindowVisible($w)) { throw "Minimizada, a janela continuou na barra de tarefas" }
Start-Process -Wait $Programa
Start-Sleep 3
if (-not [Win.Janela]::IsWindowVisible($w) -or [Win.Janela]::IsIconic($w)) { throw "A janela não voltou da bandeja" }
Write-Host "Minimizar para a bandeja e voltar: certo"
