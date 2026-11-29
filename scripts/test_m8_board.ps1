# SPDX-License-Identifier: Apache-2.0
[CmdletBinding(DefaultParameterSetName = 'Program')]
param(
    [Parameter(Mandatory)]
    [ValidateSet('m8-hsi-console', 'm8-hsi-console-no-heap', 'm8-board', 'm8-board-no-heap')]
    [string] $Profile,
    [string] $Port = 'COM5',
    [ValidateRange(1, 180)]
    [int] $TimeoutMinutes = 45,
    [Parameter(ParameterSetName = 'Build')]
    [switch] $BuildOnly,
    [Parameter(ParameterSetName = 'Capture')]
    [switch] $CaptureOnly
)

$ErrorActionPreference = 'Stop'
$PSNativeCommandUseErrorActionPreference = $false
$root = Split-Path -Parent $PSScriptRoot
$stamp = Get-Date -Format 'yyyyMMdd-HHmmss-fff'
$evidence = Join-Path $root "target/m8-evidence/$stamp-$Profile"
$null = New-Item -ItemType Directory -Path $evidence -Force
$summary = Join-Path $evidence 'run.log'
$rawCapture = Join-Path $evidence 'uart.log'
$probeOut = Join-Path $evidence 'probe-stdout.log'
$probeErr = Join-Path $evidence 'probe-stderr.log'
$uart = $null
$program = $null
$exitCode = 0

function Write-Run([string] $Message) {
    $line = '{0:HH:mm:ss.fff} {1}' -f (Get-Date), $Message
    [IO.File]::AppendAllText($summary, $line + [Environment]::NewLine)
    Write-Host $line
}

function Invoke-Logged([string] $Executable, [string[]] $Arguments) {
    Write-Run "> $Executable $($Arguments -join ' ')"
    $output = & $Executable @Arguments 2>&1
    $code = $LASTEXITCODE
    foreach ($item in $output) { Write-Run ([string] $item) }
    Write-Run "exit=$code"
    if ($code -ne 0) { throw "$Executable exited with code $code" }
}

Push-Location $root
try {
    $heapBytes = if ($Profile.EndsWith('-no-heap')) { '0' } else { '12288' }
    $expectedHeap = if ($heapBytes -eq '0') { 'false' } else { 'true' }
    $expectedClock = if ($Profile.StartsWith('m8-board')) { '72000000' } else { '8000000' }
    $mode = if ($BuildOnly) { 'build' } elseif ($CaptureOnly) { 'capture' } else { 'program' }
    Write-Run "profile=$Profile clock=$expectedClock heap-bytes=$heapBytes port=$Port mode=$mode"
    Write-Run "started=$((Get-Date).ToString('o'))"
    Invoke-Logged 'git' @('rev-parse', 'HEAD')
    Invoke-Logged 'git' @('status', '--short')

    if (!$CaptureOnly) {
        foreach ($tool in @('rustc', 'cargo', 'python', 'llvm-objdump', 'probe-rs')) {
            Invoke-Logged $tool @('--version')
        }
        $baseline = $Profile -replace '^m8', 'm7'
        $target = 'thumbv7m-none-eabi/release/anova-firmware'
        $elf = "target/$Profile/$target"
        Invoke-Logged 'cargo' @("$baseline-build")
        Invoke-Logged 'cargo' @("$Profile-build")
        Invoke-Logged 'python' @('scripts/check_m8_elf.py', $elf, '--baseline',
            "target/$baseline/$target", '--heap-bytes', $heapBytes)
        $hash = (Get-FileHash -LiteralPath $elf -Algorithm SHA256).Hash
        Write-Run "ELF=$elf SHA256=$hash"
    }

    if ($BuildOnly) {
        Write-Run 'RESULT BUILD PASS'
        return
    }

    if (!$CaptureOnly) {
        Invoke-Logged 'probe-rs' @('list')
        Write-Host 'Programming overwrites Flash. Confirm board, BOOT0 and backup before proceeding.'
        if ((Read-Host 'Type FLASH to program the displayed ELF') -cne 'FLASH') {
            Write-Run 'RESULT CANCELLED before programming'
            return
        }
        if ((Get-FileHash -LiteralPath $elf -Algorithm SHA256).Hash -cne $hash) {
            throw 'ELF changed after verification. Start a new run.'
        }
    } else {
        Write-Run 'Flashed ELF identity must come from the original programming record.'
    }

    $uart = [System.IO.Ports.SerialPort]::new($Port, 115200, 'None', 8, 'One')
    $uart.Handshake = 'None'
    $uart.WriteTimeout = 1000
    $uart.Open()
    $uart.DiscardInBuffer()
    Write-Run "UART open $Port 115200 8N1"
    if ($CaptureOnly) {
        Write-Host 'Reset or power on the board now.'
    } else {
        $probeArgs = @('download', '--chip', 'STM32F103ZETx', '--protocol', 'swd',
            '--speed', '100', '--verify', '--reset', $elf)
        Write-Run "> probe-rs $($probeArgs -join ' ')"
        $launch = @{
            FilePath = 'probe-rs'
            WorkingDirectory = $root
            ArgumentList = $probeArgs
            NoNewWindow = $true
            RedirectStandardOutput = $probeOut
            RedirectStandardError = $probeErr
            PassThru = $true
        }
        $program = Start-Process @launch
    }

    $timer = [Diagnostics.Stopwatch]::StartNew()
    $pending = ''
    $sent = $false
    $boot = $false
    $stress = $false
    $echo = $false
    $metrics = $false
    $passed = $false
    while ($timer.Elapsed.TotalMinutes -lt $TimeoutMinutes) {
        if ($null -ne $program -and $program.HasExited) {
            $program.WaitForExit()
            $code = $program.ExitCode
            foreach ($probeLog in @($probeOut, $probeErr)) {
                foreach ($line in (Get-Content -LiteralPath $probeLog)) {
                    Write-Run "probe-rs: $line"
                }
            }
            Write-Run "probe-rs exit=$code"
            $program.Dispose()
            $program = $null
            if ($code -ne 0) { throw "Programming or Verify failed (exit $code)" }
        }

        $chunk = $uart.ReadExisting()
        if ($chunk.Length -gt 0) {
            [IO.File]::AppendAllText($rawCapture, $chunk)
            $lines = ($pending + $chunk) -split '\n'
            $pending = $lines[-1]
            if ($pending.Length -gt 8192) { throw 'UART line exceeds 8192 characters.' }
            for ($index = 0; $index -lt $lines.Count - 1; $index++) {
                $line = $lines[$index].TrimEnd([char]13)
                Write-Run "UART $line"
                if ($line -match '^\[M8\] AnovaRT M8 Device Model HCLK=(\d+) heap-tlsf=(\w+)') {
                    if ($Matches[1] -ne $expectedClock -or $Matches[2] -ne $expectedHeap) {
                        throw 'Reported clock or heap does not match the requested profile.'
                    }
                    if ($boot) { throw 'Unexpected second M8 boot in this capture.' }
                    $boot = $true
                }
                if ($line -match '^\[M8\] (FAIL|PANIC)\b') { throw $line }
                if ($line -match '^\[M8\] PASS stress rounds=100000\b') { $stress = $true }
                if (!$sent -and $boot -and $line.Contains('Send one uppercase U within 120 seconds for echo')) {
                    $uart.Write('U')
                    $sent = $true
                    Write-Run 'TX U'
                }
                if ($sent -and $line -match '^U\[M8\]\s+PASS echo\s*$') { $echo = $true }
                if ($line -match '^\[M8\] DWT masked-max=[1-9]\d* samples=[1-9]\d* stack controller=\d+ worker=\d+ idle=\d+ service=\d+ MSP=\d+') {
                    $metrics = $true
                }
                if ($line -eq '[M8] PASS') {
                    if (!($boot -and $stress -and $echo -and $metrics)) {
                        throw 'Final PASS arrived without the expected boot, stress, echo or metric evidence.'
                    }
                    $passed = $true
                }
            }
        }

        if ($passed -and $null -eq $program) { break }
        Start-Sleep -Milliseconds 20
    }
    if (!$passed -or $null -ne $program) {
        throw "Timed out after $TimeoutMinutes minutes waiting for programming or UART PASS."
    }

    $observation = Read-Host 'Observe DS0. Type YES only if it continues blinking about 500 ms on/off'
    if ($observation -ceq 'YES') {
        Write-Run 'DS0 heartbeat: operator confirmed'
    } else {
        Write-Run 'DS0 heartbeat: unconfirmed'
    }
    Write-Run 'RESULT UART PASS'
} catch {
    $exitCode = 1
    Write-Run "RESULT FAIL: $($_.Exception.Message)"
} finally {
    if ($null -ne $program) {
        if (!$program.HasExited) {
            Write-Warning 'probe-rs is still running. Let it finish before starting another Flash operation.'
        }
        $program.Dispose()
    }
    if ($null -ne $uart) { $uart.Dispose() }
    Pop-Location
    Write-Host "Evidence: $evidence"
}
exit $exitCode
