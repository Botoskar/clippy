# Capturas automaticas de las ventanas de ClipEz (las 6 paginas de Ajustes y las 3 vistas del editor) en una
# sola corrida. Usa el exe con devtools, un APPDATA y una carpeta de clips temporales propios, CLIPPY_INSTANCE
# para no chocar con otro ClipEz, y pone las ventanas en el monitor que NO es el principal.
# Al terminar cierra solo los procesos que abrio (por PID) y borra solo lo que creo en %TEMP%.
#
#   powershell -NoProfile -File tools\capturas.ps1 <carpeta_de_salida> [-Exe <ClipEz.exe>] [-Tamano 1280x800] [-Video <clip.mp4>] [-UiJson '<json>'] [-Idioma es|en|pt] [-LibView grid|list|bento]
#
# Deja ajustes-01-captura.png ... ajustes-06-apariencia.png y editor-01-biblioteca.png, editor-02-editar.png,
# editor-03-salida.png en la carpeta de salida. Si no se pasa -Video, arma un clip corto con ffmpeg (tiene que
# estar en el PATH). Si se pasa -UiJson, ese JSON se escribe como ui.json en el APPDATA temporal de la corrida
# (por ejemplo '{"theme":"dark","surface_finish":"studio","color_skin":"emerald"}'). -Idioma elige el idioma de
# la interfaz (es, en o pt; por defecto es). -LibView escribe lib_view en el editor.json temporal (por defecto,
# la que elija la app: cuadrícula).
param(
    [Parameter(Mandatory = $true, Position = 0)][string]$Salida,
    [string]$Exe = "",
    [string]$Tamano = "1280x800",
    [string]$Video = "",
    [string]$UiJson = "",
    [ValidateSet("es", "en", "pt")][string]$Idioma = "es",
    [ValidateSet("grid", "list", "bento")][string]$LibView = ""
)

$ErrorActionPreference = "Stop"
Add-Type -AssemblyName System.Windows.Forms
Add-Type -AssemblyName System.Drawing

$raiz = Split-Path -Parent $PSScriptRoot
if (-not $Exe) { $Exe = Join-Path $raiz "target\fast\ClipEz.exe" }
if (-not (Test-Path -LiteralPath $Exe)) {
    throw "No esta el exe: $Exe (compilalo con: cargo build --profile fast --features devtools)"
}
$Exe = (Resolve-Path -LiteralPath $Exe).Path
$Salida = $ExecutionContext.SessionState.Path.GetUnresolvedProviderPathFromPSPath($Salida)
if ($UiJson) {
    try { $null = $UiJson | ConvertFrom-Json }
    catch { throw "UiJson no es un JSON valido: $($_.Exception.Message)" }
}
if ($Tamano -notmatch '^(\d+)x(\d+)$') { throw "Tamano invalido: $Tamano (es WxH, por ejemplo 1280x800)" }
$ancho = [int]$Matches[1]
$alto = [int]$Matches[2]

# Monitor que no es el principal (si no hay, el principal con aviso).
$monitor = [System.Windows.Forms.Screen]::AllScreens | Where-Object { -not $_.Primary } | Select-Object -First 1
if (-not $monitor) {
    Write-Warning "No hay monitor secundario: uso el principal."
    $monitor = [System.Windows.Forms.Screen]::PrimaryScreen
}
$area = $monitor.WorkingArea
$posX = $area.Left + [Math]::Max(0, [int](($area.Width - $ancho) / 2))
$posY = $area.Top + [Math]::Max(0, [int](($area.Height - $alto) / 2))
Write-Host "Monitor $($monitor.DeviceName): ventana ${ancho}x${alto} en $posX,$posY"

New-Item -ItemType Directory -Force -Path $Salida | Out-Null

# Todo lo temporal de esta corrida vive bajo $tmp (no se toca nada del usuario).
$tmp = Join-Path ([System.IO.Path]::GetTempPath()) ("capturas-clipez-" + [Guid]::NewGuid().ToString("N").Substring(0, 8))
$appdata = Join-Path $tmp "appdata"
$appDir = Join-Path $appdata "Clippy"
$clips = Join-Path $tmp "clips"
$bmpDir = Join-Path $tmp "bmp"
$importados = Join-Path $tmp "importados"
$instancia = "capturas-" + [Guid]::NewGuid().ToString("N").Substring(0, 8)

$vars = @(
    "APPDATA", "CLIPPY_INSTANCE", "CLIPPY_TEST_WINDOW", "CLIPPY_TEST_POS", "CLIPPY_TEST_PAGE",
    "CLIPPY_TEST_POINTER", "CLIPPY_TEST_POINTER_AJUSTES", "CLIPPY_TEST_VIEW", "CLIPPY_TEST_TIMELINE"
)
$previas = @{}
foreach ($v in $vars) { $previas[$v] = [Environment]::GetEnvironmentVariable($v, "Process") }
$pids = New-Object System.Collections.Generic.List[int]

function Set-Entorno([hashtable]$mapa) {
    foreach ($v in $vars) { [Environment]::SetEnvironmentVariable($v, $null, "Process") }
    [Environment]::SetEnvironmentVariable("APPDATA", $appdata, "Process")
    [Environment]::SetEnvironmentVariable("CLIPPY_INSTANCE", $instancia, "Process")
    [Environment]::SetEnvironmentVariable("CLIPPY_TEST_WINDOW", $Tamano, "Process")
    [Environment]::SetEnvironmentVariable("CLIPPY_TEST_POS", "$posX,$posY", "Process")
    foreach ($k in $mapa.Keys) { [Environment]::SetEnvironmentVariable($k, $mapa[$k], "Process") }
}

function Invoke-ClipEz {
    param([string]$Rol, [string]$Argumentos, [hashtable]$Ambiente)
    Set-Entorno $Ambiente
    $p = Start-Process -FilePath $Exe -ArgumentList $Argumentos -PassThru
    $pids.Add($p.Id) | Out-Null
    if (-not $p.WaitForExit(60000)) {
        throw "La ventana de $Rol no termino a tiempo (PID $($p.Id))"
    }
    $pids.Remove($p.Id) | Out-Null
}

function Save-Png {
    param([string]$Bmp, [string]$Png)
    if (-not (Test-Path -LiteralPath $Bmp)) { throw "No se genero la captura: $Bmp" }
    $img = [System.Drawing.Image]::FromFile($Bmp)
    try { $img.Save($Png, [System.Drawing.Imaging.ImageFormat]::Png) } finally { $img.Dispose() }
    $info = Get-Item -LiteralPath $Png
    if ($info.Length -lt 2000) { throw "El PNG salio vacio ($($info.Length) bytes): $Png" }
    Write-Host ("  {0} ({1} bytes)" -f $info.Name, $info.Length)
}

function New-Clip {
    param([string]$Fuente, [string]$Relativa, [datetime]$Fecha)
    $destino = Join-Path $clips $Relativa
    New-Item -ItemType Directory -Force -Path (Split-Path -Parent $destino) | Out-Null
    Copy-Item -LiteralPath $Fuente -Destination $destino
    (Get-Item -LiteralPath $destino).LastWriteTime = $Fecha
}

function Write-Utf8([string]$Ruta, [string]$Texto) {
    [System.IO.File]::WriteAllText($Ruta, $Texto, (New-Object System.Text.UTF8Encoding($false)))
}

try {
    New-Item -ItemType Directory -Force -Path $appDir, $clips, $bmpDir, $importados | Out-Null

    # Clip corto de prueba (con audio, para miniaturas y forma de onda).
    $fuente = Join-Path $tmp "fuente.mp4"
    if ($Video) {
        if (-not (Test-Path -LiteralPath $Video)) { throw "No existe el video: $Video" }
        Copy-Item -LiteralPath $Video -Destination $fuente
    } else {
        $ffmpeg = Get-Command ffmpeg -ErrorAction SilentlyContinue
        if (-not $ffmpeg) { throw "ffmpeg no esta en el PATH (o pasale -Video <archivo.mp4>)" }
        & $ffmpeg.Source -hide_banner -loglevel error -y `
            -f lavfi -i "testsrc2=size=1280x720:rate=30:duration=4" `
            -f lavfi -i "sine=frequency=440:sample_rate=48000:duration=4" `
            -c:v libx264 -preset veryfast -pix_fmt yuv420p -c:a aac -b:a 128k -shortest $fuente
        if ($LASTEXITCODE -ne 0 -or -not (Test-Path -LiteralPath $fuente)) { throw "ffmpeg fallo (codigo $LASTEXITCODE)" }
    }

    # Carpeta de clips: 2 juegos, clips sin juego, 4 dias distintos, un importado y un ClipEz_edit_ (en Exportados).
    $hoy = (Get-Date).Date
    New-Clip $fuente "VALORANT\VALORANT 1.mp4" ($hoy.AddHours(19.25))
    New-Clip $fuente "Fortnite\Fortnite 1.mp4" ($hoy.AddDays(-1).AddHours(21.5))
    New-Clip $fuente "ClipEz 1.mp4" ($hoy.AddDays(-2).AddHours(18))
    New-Clip $fuente "ClipEz 2.mp4" ($hoy.AddDays(-5).AddHours(15))
    $editado = "ClipEz_edit_" + $hoy.AddDays(-1).ToString("yyyy-MM-dd") + "_20-15-00.mp4"
    New-Clip $fuente (Join-Path "Exportados" $editado) ($hoy.AddDays(-1).AddHours(20.25))

    $importado = Join-Path $importados "Clip importado.mp4"
    Copy-Item -LiteralPath $fuente -Destination $importado
    (Get-Item -LiteralPath $importado).LastWriteTime = $hoy.AddHours(17)

    # config.json y library.json (el importado de afuera de la carpeta de clips) en el APPDATA temporal.
    $clipsJson = $clips.Replace("\", "\\")
    Write-Utf8 (Join-Path $appDir "config.json") ('{"output_dir":"' + $clipsJson + '","language":"' + $Idioma + '"}')
    $libJson = '{"imported":["' + $importado.Replace("\", "\\") + '"],"favorites":[]}'
    Write-Utf8 (Join-Path $appDir "library.json") $libJson
    if ($UiJson) {
        Write-Utf8 (Join-Path $appDir "ui.json") $UiJson
    }
    if ($LibView) {
        $vista = @{ grid = "Grid"; list = "List"; bento = "Bento" }[$LibView]
        Write-Utf8 (Join-Path $appDir "editor.json") ('{"lib_view":"' + $vista + '"}')
    }

    Write-Host "Ajustes:"
    $paginas = @(
        @{ Archivo = "ajustes-01-captura"; Pagina = "captura"; Nombre = "Captura" },
        @{ Archivo = "ajustes-02-audio"; Pagina = "audio"; Nombre = "Audio" },
        @{ Archivo = "ajustes-03-tiempos-atajos"; Pagina = "atajos"; Nombre = "Tiempos y atajos" },
        @{ Archivo = "ajustes-04-almacenamiento"; Pagina = "almacenamiento"; Nombre = "Almacenamiento" },
        @{ Archivo = "ajustes-05-discord"; Pagina = "discord"; Nombre = "Discord" },
        @{ Archivo = "ajustes-06-apariencia"; Pagina = "apariencia"; Nombre = "Apariencia" }
    )
    foreach ($p in $paginas) {
        $bmp = Join-Path $bmpDir ($p.Archivo + ".bmp")
        $envPagina = @{
            CLIPPY_TEST_PAGE = $p.Pagina
            CLIPPY_TEST_POINTER_AJUSTES = "wait 30; pause 900; shot $bmp; quit"
        }
        Invoke-ClipEz -Rol ("Ajustes/" + $p.Nombre) -Argumentos "--settings" -Ambiente $envPagina
        Save-Png -Bmp $bmp -Png (Join-Path $Salida ($p.Archivo + ".png"))
    }

    Write-Host "Editor:"
    $clipEditar = Join-Path $clips "ClipEz 1.mp4"
    $vistas = @(
        @{ Archivo = "editor-01-biblioteca"; Vista = "library"; Nombre = "Biblioteca"; Pausa = 3500; Extra = @{} },
        @{ Archivo = "editor-02-editar"; Vista = "edit"; Nombre = "Editar"; Pausa = 4500; Extra = @{ CLIPPY_TEST_TIMELINE = "c1|$clipEditar|0|3" } },
        @{ Archivo = "editor-03-salida"; Vista = "outbox"; Nombre = "Salida"; Pausa = 3000; Extra = @{} }
    )
    foreach ($v in $vistas) {
        $bmp = Join-Path $bmpDir ($v.Archivo + ".bmp")
        $envVista = @{ CLIPPY_TEST_VIEW = $v.Vista }
        foreach ($k in $v.Extra.Keys) { $envVista[$k] = $v.Extra[$k] }
        $envVista["CLIPPY_TEST_POINTER"] = "wait 30; pause $($v.Pausa); shot $bmp; quit"
        Invoke-ClipEz -Rol ("Editor/" + $v.Nombre) -Argumentos "--editor" -Ambiente $envVista
        Save-Png -Bmp $bmp -Png (Join-Path $Salida ($v.Archivo + ".png"))
    }
    Write-Host "Listo: $($paginas.Count + $vistas.Count) PNG en $Salida"
}
catch {
    $log = Join-Path $appDir "clippy.log"
    if (Test-Path -LiteralPath $log) {
        Write-Host "--- ultimas lineas de clippy.log ---"
        Get-Content -LiteralPath $log -Tail 15 | ForEach-Object { Write-Host $_ }
    }
    throw
}
finally {
    # Solo los procesos que arranco este script (por PID).
    foreach ($id in @($pids)) {
        $proc = Get-Process -Id $id -ErrorAction SilentlyContinue
        if ($proc) { Stop-Process -Id $id -Force -ErrorAction SilentlyContinue }
    }
    foreach ($v in $vars) { [Environment]::SetEnvironmentVariable($v, $previas[$v], "Process") }
    # Solo la carpeta temporal propia (los PNG quedan en la carpeta de salida que pidio el usuario).
    if ($tmp -and (Test-Path -LiteralPath $tmp)) {
        for ($i = 0; $i -lt 8; $i++) {
            try { Remove-Item -LiteralPath $tmp -Recurse -Force -ErrorAction Stop; break }
            catch { Start-Sleep -Milliseconds 250 }
        }
    }
}
