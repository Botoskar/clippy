# Corre un comando con el candado que comparten todas las sesiones de agentes para las pruebas que tocan toda
# la PC (CLIPPY_TEST_MODE, --test-hotkeys, medir FPS o CPU). Si otra sesión lo tiene, espera a que lo suelte.
#
#   powershell -NoProfile -File .claude/exclusivo.ps1 <comando> [<argumentos>...]
#
# El comando hereda las variables de entorno. Devuelve su código de salida. Si la sesión que lo tenía se
# muere sin soltarlo, Windows lo libera y el siguiente sigue.

if ($args.Count -eq 0) {
    Write-Error "Uso: exclusivo.ps1 <comando> [<argumentos>...]"
    exit 2
}

$mutex = New-Object System.Threading.Mutex($false, "Global\ClippyAgents.Exclusivo")
$held = $false
try {
    $taken = $false
    try {
        $taken = $mutex.WaitOne(0)
    } catch [System.Threading.AbandonedMutexException] {
        $taken = $true
    }
    if (-not $taken) {
        Write-Host "Esperando el candado Global\ClippyAgents.Exclusivo (otra sesión está probando)..."
        try {
            [void]$mutex.WaitOne()
        } catch [System.Threading.AbandonedMutexException] {
        }
    }
    $held = $true

    $cmd = $args[0]
    $rest = @($args | Select-Object -Skip 1)
    & $cmd @rest
    $code = $LASTEXITCODE
} finally {
    if ($held) { $mutex.ReleaseMutex() }
    $mutex.Dispose()
}
exit $code
