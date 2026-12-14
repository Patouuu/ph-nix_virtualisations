# Fenêtre de lancement de Phénix : prépare QEMU, compile si besoin, puis ouvre l'application.
# -Mode Lancer (défaut) ou Installateur.
param([ValidateSet('Lancer', 'Installateur')][string]$Mode = 'Lancer')
$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName PresentationFramework, PresentationCore, WindowsBase
# Identité propre dans la barre des tâches (sinon Windows affiche l'icône de PowerShell).
Add-Type -Namespace Phenix -Name Shell -MemberDefinition '[DllImport("shell32.dll")] public static extern int SetCurrentProcessExplicitAppUserModelID([MarshalAs(UnmanagedType.LPWStr)] string id);'
[void][Phenix.Shell]::SetCurrentProcessExplicitAppUserModelID('Phenix.Lanceur')

$root = Split-Path -Parent $PSScriptRoot
$logDir = Join-Path $env:TEMP 'phenix-lanceur'
New-Item -ItemType Directory -Force $logDir | Out-Null

$titres = if ($Mode -eq 'Lancer') {
    @('Outils de développement', 'Dépendances', 'QEMU intégré', 'Compilation de Phénix', 'Ouverture')
} else {
    @('Outils de développement', 'Dépendances', 'QEMU intégré', "Création de l'installateur", 'Terminé')
}

[xml]$xaml = @"
<Window xmlns="http://schemas.microsoft.com/winfx/2006/xaml/presentation"
        xmlns:x="http://schemas.microsoft.com/winfx/2006/xaml"
        Title="Phénix" Width="540" SizeToContent="Height" WindowStartupLocation="CenterScreen"
        WindowStyle="None" AllowsTransparency="True" Background="Transparent" ResizeMode="NoResize"
        FontFamily="Segoe UI" FontSize="14">
  <Border Background="#0F141B" BorderBrush="#263041" BorderThickness="1" CornerRadius="14" Padding="28,24">
    <StackPanel>
      <Grid>
        <StackPanel Orientation="Horizontal">
          <Border Width="40" Height="40" CornerRadius="10" Background="#13241A" Margin="0,0,14,0">
            <TextBlock Text="&#xEA18;" FontFamily="Segoe MDL2 Assets" FontSize="20" Foreground="#3FB950"
                       HorizontalAlignment="Center" VerticalAlignment="Center"/>
          </Border>
          <StackPanel VerticalAlignment="Center">
            <TextBlock Text="Phénix" FontSize="20" FontWeight="Bold" Foreground="#E6EDF3"/>
            <TextBlock x:Name="Sous" Foreground="#8B98A9" FontSize="12.5"/>
          </StackPanel>
        </StackPanel>
        <Button x:Name="Fermer" Content="&#xE8BB;" FontFamily="Segoe MDL2 Assets" FontSize="11"
                HorizontalAlignment="Right" VerticalAlignment="Top" Width="32" Height="32"
                Background="Transparent" Foreground="#8B98A9" BorderThickness="0" Cursor="Hand"/>
      </Grid>
      <StackPanel x:Name="Etapes" Margin="0,24,0,0"/>
      <ProgressBar x:Name="Barre" Height="4" Margin="0,18,0,0" IsIndeterminate="True"
                   Background="#1B2330" Foreground="#2F81F7" BorderThickness="0"/>
      <TextBlock x:Name="Detail" Margin="0,10,0,0" Foreground="#8B98A9" FontSize="12" TextTrimming="CharacterEllipsis"/>
      <StackPanel x:Name="Erreur" Visibility="Collapsed" Margin="0,16,0,0">
        <TextBlock x:Name="ErreurTitre" Foreground="#F85149" FontWeight="SemiBold" TextWrapping="Wrap"/>
        <TextBox x:Name="ErreurLog" Margin="0,10,0,0" Height="170" IsReadOnly="True" TextWrapping="Wrap"
                 VerticalScrollBarVisibility="Auto" Background="#0A0E14" Foreground="#C9D1D9"
                 BorderBrush="#3A1D20" FontFamily="Cascadia Mono, Consolas" FontSize="11.5" Padding="8"/>
      </StackPanel>
      <StackPanel x:Name="Actions" Orientation="Horizontal" HorizontalAlignment="Right" Margin="0,18,0,0" Visibility="Collapsed">
        <Button x:Name="Copier" Content="Copier l'erreur" Padding="14,8" Margin="0,0,10,0" Cursor="Hand"
                Background="#1B2330" Foreground="#E6EDF3" BorderBrush="#263041"/>
        <Button x:Name="Ok" Content="Fermer" Padding="18,8" Cursor="Hand"
                Background="#2F81F7" Foreground="White" BorderThickness="0"/>
      </StackPanel>
    </StackPanel>
  </Border>
</Window>
"@
$win = [Windows.Markup.XamlReader]::Load((New-Object System.Xml.XmlNodeReader $xaml))
$ui = @{}
foreach ($n in 'Sous', 'Fermer', 'Etapes', 'Barre', 'Detail', 'Erreur', 'ErreurTitre', 'ErreurLog', 'Actions', 'Copier', 'Ok') { $ui[$n] = $win.FindName($n) }
$icone = Join-Path $root 'src-tauri\icons\icon.ico'
if (Test-Path $icone) { $win.Icon = [Windows.Media.Imaging.BitmapFrame]::Create([Uri]$icone) }
$ui.Sous.Text = if ($Mode -eq 'Lancer') { 'Démarrage en cours…' } else { "Création de l'installateur…" }

$brush = { param($c) (New-Object Windows.Media.BrushConverter).ConvertFromString($c) }
$lignes = @()
foreach ($t in $titres) {
    $g = New-Object Windows.Controls.Grid
    $g.Margin = '0,5,0,5'
    $c1 = New-Object Windows.Controls.ColumnDefinition; $c1.Width = '28'
    $c2 = New-Object Windows.Controls.ColumnDefinition
    $g.ColumnDefinitions.Add($c1); $g.ColumnDefinitions.Add($c2)
    $ic = New-Object Windows.Controls.TextBlock
    $ic.FontFamily = 'Segoe MDL2 Assets'; $ic.FontSize = 13; $ic.VerticalAlignment = 'Center'
    $lb = New-Object Windows.Controls.TextBlock
    $lb.Text = $t; $lb.VerticalAlignment = 'Center'
    [Windows.Controls.Grid]::SetColumn($lb, 1)
    $g.Children.Add($ic) | Out-Null; $g.Children.Add($lb) | Out-Null
    $ui.Etapes.Children.Add($g) | Out-Null
    $lignes += , @($ic, $lb)
}

$sync = [hashtable]::Synchronized(@{ Etats = @('attente') * $titres.Count; Detail = ''; Erreur = $null; Log = ''; Fini = $false; Message = '' })

function Show-Etat {
    for ($i = 0; $i -lt $titres.Count; $i++) {
        $ic, $lb = $lignes[$i]
        switch ($sync.Etats[$i]) {
            'attente' { $ic.Text = [char]0xEA3A; $ic.Foreground = & $brush '#3A4556'; $lb.Foreground = & $brush '#6E7B8D' }
            'cours'   { $ic.Text = [char]0xE895; $ic.Foreground = & $brush '#2F81F7'; $lb.Foreground = & $brush '#E6EDF3' }
            'ok'      { $ic.Text = [char]0xE73E; $ic.Foreground = & $brush '#3FB950'; $lb.Foreground = & $brush '#C9D1D9' }
            'saute'   { $ic.Text = [char]0xE73E; $ic.Foreground = & $brush '#3FB950'; $lb.Foreground = & $brush '#8B98A9' }
            'erreur'  { $ic.Text = [char]0xE711; $ic.Foreground = & $brush '#F85149'; $lb.Foreground = & $brush '#F85149' }
        }
    }
    $ui.Detail.Text = $sync.Detail
}

# ---------------------------------------------------------------- travail en arrière-plan
$travail = {
    param($sync, $root, $logDir, $Mode)
    $ErrorActionPreference = 'Stop'

    function Get-Fin([string]$fichier, [int]$n = 40) {
        if (-not (Test-Path $fichier)) { return '' }
        try {
            $fs = [IO.File]::Open($fichier, 'Open', 'Read', 'ReadWrite')
            $txt = (New-Object IO.StreamReader($fs)).ReadToEnd(); $fs.Close()
        } catch { return '' }
        $txt = [regex]::Replace($txt, "\x1b\[[0-9;?]*[A-Za-z]", '')
        $l = $txt -split "`r?`n" | ForEach-Object { ($_ -split "`r")[-1].TrimEnd() } | Where-Object { $_ -match '\S' -and $_ -notmatch '^[\s\-\\|/█▒]+$' }
        ($l | Select-Object -Last $n) -join "`n"
    }

    function Invoke-Etape([int]$i, [string]$commande, [string]$nom) {
        $log = Join-Path $logDir "$nom.log"
        Remove-Item $log -ErrorAction SilentlyContinue
        $psi = New-Object Diagnostics.ProcessStartInfo 'cmd.exe', "/d /s /c `"$commande > `"$log`" 2>&1`""
        $psi.WorkingDirectory = $root; $psi.CreateNoWindow = $true; $psi.UseShellExecute = $false
        $p = [Diagnostics.Process]::Start($psi)
        while (-not $p.WaitForExit(400)) {
            $d = Get-Fin $log 1
            if ($d) { $sync.Detail = $d }
        }
        if ($p.ExitCode -ne 0) { throw (New-Object Exception ("LOG:" + $log)) }
    }

    $etape = 0
    try {
        # 1. Outils
        $sync.Etats[0] = 'cours'; $sync.Detail = 'Recherche de Node.js et Rust…'
        foreach ($o in @(@('node', 'Node.js (https://nodejs.org)'), @('cargo', 'Rust (https://rustup.rs)'))) {
            if (-not (Get-Command $o[0] -ErrorAction SilentlyContinue)) { throw "$($o[1]) n'est pas installé." }
        }
        $sync.Etats[0] = 'ok'

        # 2. Dépendances
        $etape = 1; $sync.Etats[1] = 'cours'
        if (Test-Path (Join-Path $root 'node_modules')) { $sync.Etats[1] = 'saute' }
        else { $sync.Detail = 'npm install…'; Invoke-Etape 1 'npm install' 'npm'; $sync.Etats[1] = 'ok' }

        # 3. QEMU
        $etape = 2; $sync.Etats[2] = 'cours'; $sync.Detail = 'Vérification de QEMU…'
        $qemu = Join-Path $root 'src-tauri\resources\qemu\qemu-system-x86_64.exe'
        if (Test-Path $qemu) { $sync.Etats[2] = 'saute' }
        else {
            $sync.Detail = 'Installation officielle de QEMU : acceptez la demande Windows…'
            Invoke-Etape 2 'powershell -NoProfile -ExecutionPolicy Bypass -File scripts\preparer-qemu.ps1 -Requis' 'qemu'
            $sync.Etats[2] = 'ok'
        }

        # 4. Compilation
        $etape = 3; $sync.Etats[3] = 'cours'
        $exe = Join-Path $root 'src-tauri\target\release\phenix.exe'
        if ($Mode -eq 'Lancer') {
            $sources = @('src', 'src-tauri\src', 'src-tauri\capabilities', 'src-tauri\tauri.conf.json', 'src-tauri\Cargo.toml', 'package.json', 'index.html') |
                ForEach-Object { Join-Path $root $_ } | Where-Object { Test-Path $_ }
            $recent = ($sources | ForEach-Object { Get-ChildItem $_ -Recurse -File -ErrorAction SilentlyContinue } | Measure-Object LastWriteTime -Maximum).Maximum
            $ajour = (Test-Path $exe) -and ((Get-Item $exe).LastWriteTime -gt $recent)
            $ouvert = Get-Process phenix -ErrorAction SilentlyContinue | Where-Object { $_.Path -eq $exe }
            if ($ajour) { $sync.Etats[3] = 'saute' }
            else {
                if ($ouvert) { throw 'Phénix est ouvert : fermez-le (icône près de l''horloge → Quitter) pour installer la mise à jour.' }
                $sync.Detail = 'Première compilation : quelques minutes…'
                Invoke-Etape 3 'npx tauri build --no-bundle' 'build'
                $sync.Etats[3] = 'ok'
            }
            # 5. Ouverture
            $etape = 4; $sync.Etats[4] = 'cours'; $sync.Detail = 'Ouverture de Phénix…'
            if (-not $ouvert -or -not $ajour) { Start-Process -FilePath $exe -WorkingDirectory (Split-Path $exe) }
            $sync.Etats[4] = 'ok'
        } else {
            $sync.Detail = 'Compilation et création de l''installateur : plusieurs minutes…'
            Invoke-Etape 3 'npx tauri build' 'build'
            $sync.Etats[3] = 'ok'
            $etape = 4; $sync.Etats[4] = 'ok'
            $sync.Message = Join-Path $root 'src-tauri\target\release\bundle\nsis'
        }
        $sync.Detail = ''
    } catch {
        $sync.Etats[$etape] = 'erreur'
        $m = $_.Exception.Message
        if ($m -like 'LOG:*') {
            $log = $m.Substring(4)
            $sync.Erreur = "L'étape « $($sync.Titres[$etape]) » a échoué."
            $sync.Log = Get-Fin $log 60
            $sync.Detail = "Journal complet : $log"
        } else { $sync.Erreur = $m; $sync.Detail = '' }
    }
    $sync.Fini = $true
}
$sync.Titres = $titres

$rs = [runspacefactory]::CreateRunspace(); $rs.Open()
$ps = [powershell]::Create().AddScript($travail).AddArgument($sync).AddArgument($root).AddArgument($logDir).AddArgument($Mode)
$ps.Runspace = $rs
$null = $ps.BeginInvoke()

$fin = $false
$timer = New-Object Windows.Threading.DispatcherTimer
$timer.Interval = [TimeSpan]::FromMilliseconds(250)
$timer.Add_Tick({
    Show-Etat
    if ($sync.Fini -and -not $script:fin) {
        $script:fin = $true
        $ui.Barre.IsIndeterminate = $false
        if ($sync.Erreur) {
            $ui.Barre.Foreground = & $brush '#F85149'; $ui.Barre.Value = 100
            $ui.Sous.Text = 'Le démarrage a échoué'
            $ui.ErreurTitre.Text = $sync.Erreur
            if ($sync.Log) { $ui.ErreurLog.Text = $sync.Log; $ui.ErreurLog.ScrollToEnd() } else { $ui.ErreurLog.Visibility = 'Collapsed' }
            $ui.Erreur.Visibility = 'Visible'; $ui.Actions.Visibility = 'Visible'
        } elseif ($Mode -eq 'Installateur') {
            $ui.Barre.Foreground = & $brush '#3FB950'; $ui.Barre.Value = 100
            $ui.Sous.Text = "L'installateur est prêt"
            $ui.Copier.Visibility = 'Collapsed'; $ui.Ok.Content = 'Ouvrir le dossier'
            $ui.Actions.Visibility = 'Visible'
        } else {
            $ui.Barre.Foreground = & $brush '#3FB950'; $ui.Barre.Value = 100
            $ui.Sous.Text = 'Phénix est ouvert'
            $t2 = New-Object Windows.Threading.DispatcherTimer
            $t2.Interval = [TimeSpan]::FromSeconds(2)
            $t2.Add_Tick({ $win.Close() }.GetNewClosure())
            $t2.Start()
        }
    }
})
$timer.Start()

$win.Add_MouseLeftButtonDown({ try { $win.DragMove() } catch {} })
$ui.Fermer.Add_Click({ $win.Close() })
$ui.Copier.Add_Click({ [Windows.Clipboard]::SetText(($sync.Erreur + "`n`n" + $sync.Log).Trim()) ; $ui.Copier.Content = 'Copié ✓' })
$ui.Ok.Add_Click({
    if ($Mode -eq 'Installateur' -and -not $sync.Erreur -and $sync.Message) { Start-Process explorer.exe $sync.Message }
    $win.Close()
})
Show-Etat
$null = $win.ShowDialog()
