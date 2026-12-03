# SPDX-License-Identifier: Apache-2.0
[CmdletBinding(DefaultParameterSetName = 'Program')]
param(
    [ValidateSet('hsi-no-heap', 'hsi-tlsf', 'hse-no-heap', 'hse-tlsf')]
    [string] $Profile = 'hsi-no-heap',
    [ValidateSet('safe', 'button', 'adc', 'buzzer', 'output', 'acceptance', 'm10', 'm10-dma', 'm10-shared', 'm11', 'm11-lcd-probe', 'm11-lcd-demo', 'm11-touch-probe')]
    [string] $Workload = 'safe',
    [string] $Port,
    [ValidateRange(1, 3600)]
    [int] $TimeoutSeconds,
    [ValidateRange(10, 4000)]
    [int] $SwdSpeed = 100,
    [string] $OutputDirectory = 'target/m9-closure',
    [switch] $FullRegression,
    [Parameter(ParameterSetName = 'Build')]
    [switch] $BuildOnly,
    [Parameter(ParameterSetName = 'Preview')]
    [switch] $DryRun,
    [Parameter(ParameterSetName = 'Program')]
    [switch] $AuthorizeFlash
)

$ErrorActionPreference = 'Stop'
$PSNativeCommandUseErrorActionPreference = $false
$root = Split-Path -Parent (Split-Path -Parent $PSScriptRoot)
if ($FullRegression -and $Workload -notin @('m11', 'm11-lcd-demo')) { throw 'FullRegression is available for the M11 model and LCD demo workloads.' }
if (!$PSBoundParameters.ContainsKey('TimeoutSeconds')) {
    $TimeoutSeconds = if ($FullRegression -or $Workload -in @('safe', 'acceptance', 'm10')) {
        2700
    } elseif ($Workload -eq 'm11-lcd-demo') {
        120
    } else {
        60
    }
}
$feature = @{
    safe = 'm9'; button = 'm9-button-probe'; adc = 'm9-adc-probe'
    buzzer = 'm9-buzzer-diagnostic'; output = 'm9-output-bench'; acceptance = 'm9-acceptance'
    m10 = 'm10-probe'
    'm10-dma' = 'm10-dma-irq'
    'm10-shared' = 'm10-shared-bus'
    m11 = 'm11-acceptance'
    'm11-lcd-probe' = 'm11-lcd-probe'
    'm11-lcd-demo' = 'm11-lcd-demo'
    'm11-touch-probe' = 'm11-touch-probe'
}[$Workload]
$features = @($feature)
if (!$Workload.StartsWith('m11')) { $features += 'confirmed-usart1' }
if ($Profile.StartsWith('hse')) { $features += 'confirmed-hse-8mhz' }
if ($Profile.EndsWith('-tlsf')) { $features += 'heap-tlsf' }
$target = switch ($Workload) {
    'm10' { "target/m10/$Profile" }
    'm10-dma' { "target/m10/dma-irq/$Profile" }
    'm10-shared' { "target/m10/shared-bus/$Profile" }
    'm11' { "target/m11/$Profile" }
    'm11-lcd-probe' { "target/m11/lcd-probe/$Profile" }
    'm11-lcd-demo' { "target/m11/lcd-demo/$Profile" }
    'm11-touch-probe' { "target/m11/touch-probe/$Profile" }
    default { "target/m9-closure-build/$Workload/$Profile" }
}
$elf = "$target/thumbv7m-none-eabi/release/anova-firmware"
$buildArgs = @('build', '--locked', '--release', '--target', 'thumbv7m-none-eabi',
    '-p', 'anova-firmware', '--features', ($features -join ','), '--target-dir', $target)
$probeArgs = @('--protocol', 'swd', '--speed', [string] $SwdSpeed, '--non-interactive')
$chipArgs = @('--chip', 'STM32F103ZETx') + $probeArgs

if ($DryRun) {
    Write-Output "cargo $($buildArgs -join ' ')"
    Write-Output "probe-rs download $($chipArgs -join ' ') --probe <ST-Link ID> --binary-format elf --verify $elf"
    Write-Output "Open UART at 115200 8N1, reset, capture for $TimeoutSeconds seconds, then read CPUID."
    return
}
if (!$BuildOnly -and !$AuthorizeFlash) {
    throw 'Programming overwrites Flash. Confirm board, BOOT0, jumper placement and backup before passing -AuthorizeFlash.'
}
if (($Workload.StartsWith('m10') -or $Workload.StartsWith('m11')) -and !$BuildOnly -and !$Port) {
    throw 'Specify the confirmed USART1 COM port for the selected board workload.'
}

Push-Location $root
$uart = $null
try {
    $stamp = Get-Date -Format 'yyyyMMdd-HHmmss-fff'
    $evidence = Join-Path $OutputDirectory "$stamp-$Workload-$Profile"
    $null = New-Item -ItemType Directory -Path $evidence
    $evidence = Convert-Path -LiteralPath $evidence
    $summary = Join-Path $evidence 'run.log'
    function Write-Run([string] $Message) {
        $line = "$(Get-Date -Format o) $Message"
        Add-Content -LiteralPath $summary -Value $line -Encoding utf8
        Write-Host $line
    }
    function Invoke-Logged([string] $Executable, [string[]] $Arguments) {
        Write-Run "> $Executable $($Arguments -join ' ')"
        $timer = [Diagnostics.Stopwatch]::StartNew()
        $output = & $Executable @Arguments 2>&1
        $code = $LASTEXITCODE
        foreach ($item in $output) { Write-Run ([string] $item) }
        Write-Run "exit=$code duration_ms=$($timer.ElapsedMilliseconds)"
        if ($code -ne 0) { throw "$Executable exited with code $code" }
        return $output
    }
    function Test-Swd {
        $cpuid = Invoke-Logged 'probe-rs' (@('read') + $chipArgs + @('b32', '0xE000ED00', '1'))
        if (($cpuid -join "`n") -notmatch '\b411fc231\b') {
            throw 'Unexpected Cortex-M3 CPUID.'
        }
    }

    Write-Run "board=Three Blue Whales Elite ME V6 MCU=STM32F103ZET6 workload=$Workload profile=$Profile"
    $null = Invoke-Logged 'git' @('rev-parse', 'HEAD')
    $null = Invoke-Logged 'git' @('status', '--short', '--branch')
    $null = Invoke-Logged 'rustc' @('-Vv')
    $null = Invoke-Logged 'cargo' $buildArgs
    $hash = (Get-FileHash -LiteralPath $elf -Algorithm SHA256).Hash
    Write-Run "ELF=$elf SHA256=$hash"
    $null = Invoke-Logged 'llvm-size' @($elf)
    $null = Invoke-Logged 'llvm-size' @('-A', $elf)
    if ($BuildOnly) {
        Write-Run 'RESULT BUILD PASS'
        return
    }

    $null = Invoke-Logged 'probe-rs' @('--version')
    $probes = Invoke-Logged 'probe-rs' @('list')
    $stLinks = @($probes | ForEach-Object {
        if ($_ -match ' -- ([0-9a-f]{4}:[0-9a-f]{4}:\S+) \(ST-LINK\)') { $Matches[1] }
    })
    if ($stLinks.Count -ne 1) { throw "Expected one ST-Link, found $($stLinks.Count)." }
    $probeArgs += @('--probe', $stLinks[0])
    $chipArgs = @('--chip', 'STM32F103ZETx') + $probeArgs
    if (!$Port) {
        $ports = @(Get-CimInstance Win32_SerialPort | Where-Object {
            $_.Name -match 'ST[- ]?Link|STMicroelectronics'
        } | Select-Object -ExpandProperty DeviceID -Unique)
        if ($ports.Count -ne 1) { throw 'Could not identify a unique ST-Link COM port. Specify -Port.' }
        $Port = $ports[0]
    }
    Test-Swd
    $uart = [IO.Ports.SerialPort]::new($Port, 115200, 'None', 8, 'One')
    $uart.Open()
    if ((Get-FileHash -LiteralPath $elf -Algorithm SHA256).Hash -cne $hash) {
        throw 'ELF changed after hashing.'
    }
    $null = Invoke-Logged 'probe-rs' (@('download') + $chipArgs + @('--binary-format', 'elf', '--verify', $elf))
    $uart.DiscardInBuffer()
    $null = Invoke-Logged 'probe-rs' (@('reset') + $chipArgs)
    Write-Run "UART $Port at 115200 8N1 for $TimeoutSeconds seconds"
    $raw = Join-Path $evidence 'uart.log'
    $timer = [Diagnostics.Stopwatch]::StartNew()
    $echoSent = $false
    $tail = ''
    $earlyMarker = @{
        'm10-dma' = '^\[M10\] DMA IRQ (?:PASS|FAIL).*remaining_claims=\d+\s*$'
        'm10-shared' = '^\[M10\] SHARED BUS (?:PASS|FAIL).*worker-PSP=\d+\s*$'
        'm11' = '^\[M11\] SUMMARY (?:BLOCKED software=PASS physical=BLOCKED visual=PENDING|FAIL software=.*)\s*$'
        'm11-lcd-probe' = '^\[M11\] LCD ID (?:READ controller=\S+|FAIL .*)\s*$'
        'm11-lcd-demo' = '^\[M11\] SUMMARY (?:BLOCKED software=PASS physical=BLOCKED visual=PENDING|FAIL software=.*)\s*$|^\[(?:PANIC|FAULT)\]'
        'm11-touch-probe' = '^\[M11\] TOUCH RAW (?:PASS|PENDING) samples=.* released=(?:true|false)\r?$|^\[M11\] TOUCH RAW FAIL \w+\r?$'
    }[$Workload]
    if ($FullRegression) {
        $earlyMarker = '^\[M8\] PASS\s*$|^\[M11\] SUMMARY FAIL\b|^\[(?:PANIC|FAULT)\]'
    }
    while ($timer.Elapsed.TotalSeconds -lt $TimeoutSeconds) {
        $chunk = $uart.ReadExisting()
        if ($chunk.Length -gt 0) {
            [IO.File]::AppendAllText($raw, $chunk)
            if ($earlyMarker -and (Select-String -LiteralPath $raw -Pattern $earlyMarker -Quiet)) {
                break
            }
            if (($FullRegression -or $Workload -in @('safe', 'acceptance', 'm10')) -and !$echoSent) {
                $tail += $chunk
                if ($tail.Contains('Send one uppercase U within 120 seconds for echo')) {
                    $uart.Write('U')
                    $echoSent = $true
                    Write-Run 'UART TX U'
                }
                if ($tail.Length -gt 256) { $tail = $tail.Substring($tail.Length - 256) }
            }
        }
        Start-Sleep -Milliseconds 20
    }
    Test-Swd
    if (!(Test-Path -LiteralPath $raw)) { throw 'UART capture timed out without data.' }
    $expectedClock = if ($Profile.StartsWith('hse')) { '72000000' } else { '8000000' }
    $expectedHeap = if ($Profile.EndsWith('-tlsf')) { 'TLSF' } else { 'none' }
    if (!(Select-String -LiteralPath $raw -Pattern "^\[M7\] CLOCK $expectedClock Hz HEAP=$expectedHeap\b" -Quiet)) {
        throw 'Requested clock and heap were not confirmed in UART capture.'
    }
    $failures = @(Select-String -LiteralPath $raw -Pattern '^\[(?:M[12789]|M10|M11|PANIC|FAULT)\].*\b(?:FAIL|PANIC|HardFault|BusFault|UsageFault)\b|^\[(?:PANIC|FAULT)\]')
    foreach ($failure in $failures) { Write-Run "UART FAILURE $($failure.Line)" }
    if ($failures.Count -gt 0) { throw 'UART reported a failure.' }
    $markers = @{
        safe = '^\[M8\] PASS\s*$'
        acceptance = '^\[M8\] PASS\s*$'
        button = '^\[M9\]\[BUTTON\]\[EXTI\] READY\b'
        adc = '^\[M9\]\[ADC\]\[PROBE\] RAW='
        buzzer = '^\[M9\]\[BUZZER\].*READY'
        output = '^\[M9\]\[OUTPUT\] COMPLETE\b'
        m10 = '^\[M10\] PROBE PASS\s*$'
        'm10-dma' = '^\[M10\] DMA IRQ PASS .*remaining_claims=0\s*$'
        'm10-shared' = '^\[M10\] SHARED BUS PASS .*controller-PSP=\d+ worker-PSP=\d+\s*$'
        'm11' = '^\[M11\] SUMMARY BLOCKED software=PASS physical=BLOCKED visual=PENDING\s*$'
        'm11-lcd-probe' = '^\[M11\] LCD ID READ controller=\S+\s*$'
        'm11-lcd-demo' = '^\[M11\] LCD DEMO software=Ok\(\(\)\) visual=PENDING\s*$'
        'm11-touch-probe' = '^\[M11\] TOUCH RAW (?:PASS|PENDING)\b'
    }
    if (!(Select-String -LiteralPath $raw -Pattern $markers[$Workload] -Quiet)) {
        throw 'UART timed out before the workload marker.'
    }
    if ($Workload -eq 'm11-lcd-demo' -and !(Select-String -LiteralPath $raw -Pattern $markers['m11'] -Quiet)) {
        throw 'UART timed out before the M11 stack and software summary.'
    }
    if ($Workload -eq 'acceptance') {
        foreach ($marker in @(
            '^\[M9\]\[EXTI\] PASS.*EXPECTED_DROPS=2\b',
            '^\[M9\]\[TIM4\] PASS.*UPDATE_IRQS=1\b',
            '^\[M9\]\[PWM\] PASS START_STOP_ROUNDS=1000\b',
            '^\[M9\]\[BUZZER\].*TIMER_STOP=true\b',
            '^\[M7\] M9 ADC_STRESS conversions=10000 error=None\b',
            '^\[M7\] QUEUE STRESS PASS count=1000000\b',
            '^\[M9\]\[ADC\] PASS\b'
        )) {
            if (!(Select-String -LiteralPath $raw -Pattern $marker -Quiet)) {
                throw "UART timed out before marker $marker"
            }
        }
    }
    if ($Workload -eq 'm10') {
        foreach ($marker in @('^\[M8\] PASS\s*$', '^\[M10\] DMA IRQ PASS .*remaining_claims=0\s*$')) {
            if (!(Select-String -LiteralPath $raw -Pattern $marker -Quiet)) {
                throw "UART timed out before marker $marker"
            }
        }
    }
    if ($FullRegression) {
        foreach ($marker in @('^\[M7\] QUEUE STRESS PASS count=1000000\b', '^\[M7\] PASS\s*$', '^\[M8\] PASS\s*$')) {
            if (!(Select-String -LiteralPath $raw -Pattern $marker -Quiet)) {
                throw "UART timed out before marker $marker"
            }
        }
    }
    Write-Run 'RESULT CAPTURE COMPLETE. Evaluate physical checks and acceptance separately.'
} catch {
    if ($summary -and (Test-Path -LiteralPath $evidence)) {
        Write-Run "RESULT FAIL $($_.Exception.Message)"
    }
    throw
} finally {
    if ($null -ne $uart) { $uart.Dispose() }
    Pop-Location
}
