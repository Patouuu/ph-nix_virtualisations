# Copie QEMU (x86_64 uniquement) dans src-tauri\resources\qemu pour l'integrer a Phenix.
# Source : l'installation officielle de QEMU (installee via winget si absente).
param([switch]$Requis)
$ErrorActionPreference = 'Stop'
$racine = Split-Path -Parent $PSScriptRoot
$dest = Join-Path $racine 'src-tauri\resources\qemu'

if (Test-Path (Join-Path $dest 'qemu-system-x86_64.exe')) { Write-Host 'QEMU deja integre.'; exit 0 }

$sources = @("$env:ProgramFiles\qemu", "${env:ProgramFiles(x86)}\qemu")
$src = $sources | Where-Object { Test-Path (Join-Path $_ 'qemu-system-x86_64.exe') } | Select-Object -First 1

if (-not $src) {
    Write-Host 'QEMU absent : installation officielle via winget (acceptez la demande Windows)...'
    winget install --id SoftwareFreedomConservancy.QEMU -e --silent --accept-package-agreements --accept-source-agreements
    $src = $sources | Where-Object { Test-Path (Join-Path $_ 'qemu-system-x86_64.exe') } | Select-Object -First 1
}
if (-not $src) {
    Write-Host '[ERREUR] QEMU introuvable apres installation.'
    if ($Requis) { exit 1 } else { exit 0 }
}

Write-Host "Copie de QEMU depuis $src ..."
New-Item -ItemType Directory -Force $dest | Out-Null
$fichiers = Get-ChildItem $src -File | Where-Object {
    $_.Extension -eq '.dll' -or
    $_.Name -in @('qemu-system-x86_64.exe', 'qemu-system-x86_64w.exe', 'qemu-img.exe') -or
    $_.Name -like 'COPYING*' -or $_.Name -like 'LICENSE*' -or $_.Name -like 'README*'
}
$fichiers | Copy-Item -Destination $dest -Force

# Firmwares et cartes clavier, sans ceux des autres architectures (ARM, RISC-V...).
$share = Join-Path $src 'share'
if (Test-Path $share) {
    $exclus = 'edk2-(arm|aarch64|riscv|loongarch)|^(u-boot|opensbi|skiboot|slof|s390|hppa|openbios|palcode|qemu_vga\.ndrv|npcm|vof|canyonlands|petalogix|bamboo|pnv|QEMU,)'
    Get-ChildItem $share -Recurse -File | Where-Object { $_.Name -notmatch $exclus } | ForEach-Object {
        $rel = $_.FullName.Substring($share.Length).TrimStart('\')
        $cible = Join-Path (Join-Path $dest 'share') $rel
        New-Item -ItemType Directory -Force (Split-Path $cible) | Out-Null
        Copy-Item $_.FullName $cible -Force
    }
}
$taille = [math]::Round(((Get-ChildItem $dest -Recurse -File | Measure-Object Length -Sum).Sum / 1MB))
Write-Host "QEMU integre ($taille Mo)."
